import { describe, expect, it } from "vitest";
import { fleet, withFactory } from "./fleet";
import type { Column, FlowCard } from "./flow/place";
import { destinations, foundRows, joined, nest, search, settingRows, under, type Command, type Destination } from "./jump";
import { section, tally } from "./jumpBrief";
import { settingsToFind } from "./settingSpots";
import type { AnyRecord, FoundIssue } from "./api";
import { factoryStatus, ME, onCommit, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";

const machines = () =>
  fleet(
    [
      sample(ME, 1),
      sample(OTHER, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" }),
      terminal(ME, "t2", "w1", "exited", { exit_code: 2 }),
      workspace(OTHER, "w2", "tidy readme"),
      terminal(OTHER, "t3", "w2", "running"),
      session(OTHER, "s3", "w2", "t3", "working"),
    ],
    settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "mini", address: "b", key: "" }] }),
  );

describe("destinations", () => {
  it("finds a workspace on a commit by the commit it shows", () => {
    const found = search(destinations(fleet([sample(ME, 1), onCommit(ME, "w1", "far away"), terminal(ME, "t1", "w1")], settings())), "fedcba9");
    expect(found.map((d) => d.title)).toEqual(["far away / shell", "New shell in far away"]);
  });

  it("says a live factory run's stuck session is quiet, as every other view does", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "stuck")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    expect(destinations(run)[0]).toMatchObject({ kind: "terminal", terminal: "t1", label: "Quiet 10+ min", glyph: "stuck" });
  });

  it("says a held-up run's stage on its ended session, with the whole reason beside it", () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1027-2"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "finished")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w1"], reason } }));
    expect(destinations(run)[0]).toMatchObject({ kind: "terminal", terminal: "t1", label: "Stuck · gate red: make check…", fullLabel: `Stuck · ${reason}`, glyph: "done" });
    expect(search(destinations(run), "fails on main").map((d) => d.key)).toEqual(["t1"]);
  });

  it("finds a failed shell in a factory run by its own state, though its label says the run's stage", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/214-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working"), terminal(ME, "t2", "w1", "exited", { exit_code: 2 })];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { o__r__214__1: ["w1"] }));
    expect(search(destinations(run), "failed").map((d) => [d.key, d.kind === "terminal" && d.label])).toEqual([["t2", "Building"]]);
  });

  it("lists what needs you first, then what works, then what rests, then what cannot be reached, whatever machine holds it", () => {
    const records = [
      sample(ME, 1),
      sample(OTHER, 1),
      workspace(ME, "w1", "quiet one"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "idle"),
      terminal(ME, "t2", "w1", "running"),
      workspace(ME, "w2", "busy one"),
      terminal(ME, "t3", "w2", "running"),
      session(ME, "s3", "w2", "t3", "working"),
      terminal(ME, "t4", "w2", "exited", { exit_code: 1 }),
      workspace(ME, "w3", "asking one"),
      terminal(ME, "t5", "w3", "running"),
      session(ME, "s5", "w3", "t5", "waiting_for_you"),
      workspace(OTHER, "w4", "far one"),
      terminal(OTHER, "t6", "w4", "unreachable"),
      session(OTHER, "s6", "w4", "t6", "unreachable"),
    ];
    const listed = destinations(fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "mini", address: "b", key: "" }] }), {}, [ME]));
    const live = listed.flatMap((d) => (d.kind === "terminal" ? [[d.title, d.standing]] : []));
    expect(live).toEqual([
      ["asking one / opus", "need"],
      ["busy one / shell", "need"],
      ["busy one / opus", "need"],
      ["quiet one / opus", "rest"],
      ["quiet one / shell", "rest"],
      ["far one / opus", "away"],
    ]);
  });

  it("leaves a session the factory tends out of what needs you, as the board does", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "stuck")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    expect(destinations(run)[0]).toMatchObject({ terminal: "t1", standing: "busy" });
  });

  it("lists every terminal in the fleet with its workspace, name, state and machine, then a new shell per workspace", () => {
    const all = destinations(machines());
    expect(all.map((d) => d.title)).toEqual(["fix login / sonnet", "fix login / shell", "tidy readme / opus", "New shell in fix login", "New shell in tidy readme"]);
    expect(all[0]).toMatchObject({ kind: "terminal", terminal: "t1", label: "Needs you", glyph: "waiting", machine: "studio" });
    expect(all[1]).toMatchObject({ kind: "terminal", terminal: "t2", label: "Failed · exit 2", glyph: "failed" });
    expect(all[2]).toMatchObject({ machine: "mini", glyph: "working" });
    expect(all[3]).toMatchObject({ kind: "shell", workspace: "w1" });
  });
});

describe("search", () => {
  it("keeps every destination for an empty query", () => {
    expect(search(destinations(machines()), "  ")).toHaveLength(5);
  });

  it("keeps a destination only when every word is in its workspace, name, state, project, branch or machine", () => {
    const titles = (query: string) => search(destinations(machines()), query).map((d) => d.title);
    expect(titles("LOGIN needs")).toEqual(["fix login / sonnet"]);
    expect(titles("mini")).toEqual(["tidy readme / opus", "New shell in tidy readme"]);
    expect(titles("demo failed")).toEqual(["fix login / shell"]);
    expect(titles("new shell tidy")).toEqual(["New shell in tidy readme"]);
    expect(titles("nothing-like-this")).toEqual([]);
  });

  it("finds a row by what it reads, taking a slash as a break between words", () => {
    const titles = (query: string) => search(destinations(machines()), query).map((d) => d.title);
    expect(titles("tidy readme / opus")).toEqual(["tidy readme / opus"]);
    expect(titles("readme/opus")).toEqual(["tidy readme / opus"]);
  });

  describe("rows found only by what they do not show", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1"),
      session(ME, "s1", "w1", "t1", "waiting_for_you"),
      terminal(ME, "t2", "w1", "running"),
      workspace(ME, "w2", "demo notes"),
      terminal(ME, "t3", "w2"),
      session(ME, "s3", "w2", "t3", "idle"),
      workspace(ME, "w3", "tidy readme"),
      workspace(ME, "w4", "fix demo copy", { project: "p2" }),
      terminal(ME, "t4", "w4"),
      session(ME, "s4", "w4", "t4", "idle"),
    ];
    const listed = (query: string, more: AnyRecord[] = []) => {
      const all = destinations(fleet([...records, ...more], settings({ projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }, { id: "p2", name: "site", repo: "/tmp/site.git" }] })));
      return search(all, query).map((d) => [d.title, section(d)]);
    };

    it("come after every row that shows the typed words, under Other matches, though one of them needs you", () => {
      expect(listed("demo")).toEqual([
        ["demo notes / opus", "Idle"],
        ["fix demo copy / opus", "Idle"],
        ["New shell in demo notes", "New shell"],
        ["New shell in fix demo copy", "New shell"],
        ["Archive tidy readme…", "Archive"],
        ["fix login / opus", "Other matches"],
        ["fix login / shell", "Other matches"],
        ["New shell in fix login", "Other matches"],
        ["New shell in tidy readme", "Other matches"],
      ]);
    });

    it("sink only below rows of their own kind, so a project's cards leave its sessions under their headings", () => {
      const card: FlowCard = { key: "o__r__12__1", kind: "run", column: "building", project: "p1", title: "tidy the readme", issue: 12, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
      const headings: Record<Column, string> = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
      const projects = [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }];
      const all = destinations(fleet(records.slice(0, 5), settings()), [], { cards: [card], projects, headings });
      expect(search(all, "demo").map((d) => [d.title, section(d)])).toEqual([
        ["fix login / opus", "Needs you"],
        ["fix login / shell", "Needs you"],
        ["New shell in fix login", "New shell"],
        ["#12 tidy the readme", "Issues and pull requests"],
      ]);
    });

    it("keep their own headings when nothing found shows the words", () => {
      expect(listed("readme demo")).toEqual([
        ["New shell in tidy readme", "New shell"],
        ["Archive tidy readme…", "Archive"],
      ]);
      expect(listed("demo needs")).toEqual([["fix login / opus", "Needs you"]]);
    });

    it("stay with a piece of work whose other terminal shows the words", () => {
      const renamed = [workspace(ME, "w5", "write guide"), terminal(ME, "t5", "w5"), session(ME, "s5", "w5", "t5", "idle", { name: "demo pass" }), terminal(ME, "t6", "w5", "running")];
      const found = listed("demo", renamed);
      const at = found.findIndex(([title]) => title === "write guide / shell");
      expect(found[at - 1][0]).toMatch(/^write guide \/ /);
      expect(found[at][1]).toBe("Idle");
    });

    it("count a machine's name as shown, since the machine column shows it", () => {
      const heads = listed("studio").map(([, head]) => head);
      expect(heads).toContain("Needs you");
      expect(heads).not.toContain("Other matches");
    });
  });
});

describe("a piece of work's terminals in the palette", () => {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac/1759-1"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "idle"),
    terminal(ME, "t2", "w1", "running", { version: 2 }),
    workspace(ME, "w2", "fac/1759-1-g1"),
    terminal(ME, "t3", "w2", "running"),
    workspace(ME, "w3", "fix login"),
    terminal(ME, "t4", "w3", "running"),
    session(ME, "s4", "w3", "t4", "idle"),
    terminal(ME, "t5", "w3", "exited", { exit_code: 1 }),
    workspace(ME, "w4", "tidy readme"),
    terminal(ME, "t6", "w4", "running"),
    session(ME, "s6", "w4", "t6", "working"),
  ];
  const listed = () => {
    const statuses = factoryStatus("p1", { o__r__1759__1: ["w1"] });
    return destinations(withFactory(fleet(records, settings()), statuses)).flatMap((d) => (d.kind === "terminal" ? [d] : []));
  };

  it("keeps a workspace's terminals together under the most urgent of them, its sessions first", () => {
    expect(listed().map((d) => [d.path, d.standing])).toEqual([
      ["fix login / shell", "need"],
      ["fix login / opus", "need"],
      ["tidy readme / opus", "busy"],
      ["fac/1759-1 / opus", "rest"],
      ["fac/1759-1 / shell", "rest"],
      ["fac/1759-1-g1 / gate", "rest"],
    ]);
  });

  it("puts a factory run's gate workspace with the run's own workspace, as one piece of work", () => {
    const groups = listed().map((d) => d.group);
    expect(groups[3]).toBe(groups[4]);
    expect(groups[5]).toBe(groups[3]);
    expect(new Set(groups).size).toBe(3);
  });

  it("tells which rows go under the row before them and counts each piece of work once", () => {
    const shown = listed();
    expect(shown.map((_, i) => joined(shown, i))).toEqual([false, true, false, false, true, true]);
    expect(shown.map((_, i) => under(shown, i))).toEqual([undefined, "opus", undefined, undefined, "shell", "fac/1759-1-g1 / gate"]);
    expect(tally(shown)).toEqual(new Map([["Needs you", 1], ["Working", 1], ["Idle", 1]]));
    expect(tally(shown.slice(1)).get("Needs you")).toBe(1);
  });
});

describe("a factory run's terminals in the palette", () => {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac/1759-1"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "working"),
    terminal(ME, "t2", "w1", "running", { version: 2 }),
    workspace(ME, "w2", "fix login"),
    terminal(ME, "t3", "w2"),
    session(ME, "s3", "w2", "t3", "working"),
  ];
  const run = () => {
    const statuses = factoryStatus("p1", { o__r__1759__1: ["w1"] });
    statuses.p1.runs[0] = { ...statuses.p1.runs[0], title: "fix: the cart total drops the discount" };
    return destinations(withFactory(fleet(records, settings()), statuses));
  };

  it("names each by the run's issue and title, with its workspace and name as its path", () => {
    expect(run().flatMap((d) => (d.kind === "terminal" ? [[d.title, d.path, d.work?.issue]] : []))).toEqual([
      ["#1759 fix: the cart total drops the discount", "fac/1759-1 / opus", 1759],
      ["#1759 fix: the cart total drops the discount", "fac/1759-1 / shell", 1759],
      ["fix login / opus", "fix login / opus", undefined],
    ]);
  });

  it("finds them by the words of the issue's title, and still by their workspace and name", () => {
    expect(search(run(), "cart discount").map((d) => d.key)).toEqual(["t1", "t2"]);
    expect(search(run(), "fac/1759-1 / shell").map((d) => d.key)).toEqual(["t2", "new-shell:w1"]);
  });

  it("keeps the workspace and name as the title when the run's title is empty", () => {
    const statuses = factoryStatus("p1", {}, { o__r__1759__1: { kind: "stuck", workspaces: ["w1"] } });
    const found = destinations(withFactory(fleet(records, settings()), statuses)).find((d) => d.key === "t1");
    expect(found).toMatchObject({ title: "fac/1759-1 / opus", path: "fac/1759-1 / opus" });
    expect(found).not.toHaveProperty("work");
  });
});

describe("briefs in the palette", () => {
  it("finds a session by its title and shows the title under its name", () => {
    const withBriefs = fleet(
      [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "idle")],
      settings(),
      { s1: { title: "make the button blue", now: null }, s2: { title: "write the release notes", now: null } },
    );
    const found = search(destinations(withBriefs), "release");
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ kind: "terminal", terminal: "t2", title: "fix login / opus 2", subtitle: "write the release notes" });
  });
});

describe("views and actions in the palette", () => {
  const command = (key: string, title: string, also = ""): Command => ({ key, title, group: "Go to", about: `About ${title}`, also, run: () => {} });
  const commands = [command("timeline", "Timeline", "turns clock"), command("factory", "Factory", "issues runs")];

  it("lists them after the fleet's terminals and before the new shells", () => {
    const all = destinations(machines(), commands);
    expect(all.map((d) => d.title)).toEqual(["fix login / sonnet", "fix login / shell", "tidy readme / opus", "Timeline", "Factory", "New shell in fix login", "New shell in tidy readme"]);
    expect(all[3]).toMatchObject({ kind: "command", key: "command:timeline", command: commands[0] });
  });

  it("finds one by its name or the other words it carries, and puts it first once something is typed", () => {
    const withFactory = fleet([workspace(ME, "w1", "fix the factory floor"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    const all = destinations(withFactory, commands);
    expect(search(all, "turns").map((d) => d.title)).toEqual(["Timeline"]);
    expect(search(all, "factory").map((d) => d.title)).toEqual(["Factory", "fix the factory floor / opus", "New shell in fix the factory floor"]);
    expect(search(all, "").map((d) => d.title)).toEqual(["fix the factory floor / opus", "Timeline", "Factory", "New shell in fix the factory floor"]);
  });
});

describe("settings in the palette", () => {
  const commands: Command[] = [{ key: "settings-factory", title: "Settings: Factory", group: "Do", about: "Open the Factory page of Settings.", run: () => {} }];
  const settingsFound = settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" });
  const withFactory = fleet([workspace(ME, "w1", "look over the factory"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
  const all = [...destinations(withFactory, commands), ...settingRows(settingsFound)];

  it("makes a row for each setting, titled by its label and keyed by where it opens", () => {
    const rows = settingRows(settingsFound);
    expect(rows).toHaveLength(settingsFound.length);
    expect(rows.find((d) => d.title === "Look for issues every")).toMatchObject({ kind: "setting", key: "setting:/settings/factory#poll_seconds", machine: "" });
  });

  it("keeps them out of the list until something is typed", () => {
    expect(search(all, "").some((d) => d.kind === "setting")).toBe(false);
  });

  it("puts a setting whose label holds the words after the views and actions and before the terminals", () => {
    expect(search(all, "look").map((d) => d.title)).toEqual(["Look for issues every", "look over the factory / opus", "New shell in look over the factory", "Check PRs for feedback every"]);
    expect(search(all, "catch-up").map((d) => d.title)).toEqual(["Catch-up when you come back"]);
  });

  it("puts a setting found only by its page or its help after the terminals and shells", () => {
    const titles = search(all, "factory").map((d) => d.title);
    expect(titles.slice(0, 3)).toEqual(["Settings: Factory", "look over the factory / opus", "New shell in look over the factory"]);
    expect(titles).toContain("Claim new issues");
    const runs = search(all, "runs").filter((d) => d.kind === "setting").map((d) => d.title);
    expect(runs[0]).toBe("Runs at once");
    expect(runs.indexOf("Claim new issues")).toBeGreaterThan(0);
  });

  it("marks a setting found only by its page or its help as loose, and one found by its label not", () => {
    const loose = (query: string) => search(all, query).flatMap((d) => (d.kind === "setting" ? [[d.title, d.loose === true]] : []));
    expect(loose("runs")).toContainEqual(["Runs at once", false]);
    expect(loose("runs")).toContainEqual(["Claim new issues", true]);
    expect(loose("look")).toEqual([
      ["Look for issues every", false],
      ["Check PRs for feedback every", true],
    ]);
  });

  it("still finds Claim new issues and Run the Director by pause, which each was named for", () => {
    expect(search(all, "pause").filter((d) => d.kind === "setting").map((d) => d.title)).toEqual(["Claim new issues", "Run the Director", "Max sessions"]);
    expect(search(all, "paused").filter((d) => d.kind === "setting").map((d) => d.title)).toEqual(["Claim new issues"]);
  });

  it("finds a machine's Take new work by pause and by its name, and opens its row", () => {
    const [mini] = fleet([], settings({ machines: [{ id: OTHER, name: "mini", address: "b", key: "" }], paused: [OTHER] }), {}, []);
    const found = settingRows(settingsToFind({ machines: [mini], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }));
    for (const query of ["pause", "take new work"]) {
      expect(search(found, query).find((d) => d.title === "Take new work")).toMatchObject({ kind: "setting", key: `setting:/settings/machines/${OTHER}#pause` });
    }
  });

  it("puts settings found by a number in their value after the terminals and shells, loose like any other found by its value", () => {
    const numbered = fleet([workspace(ME, "w1", "bump to 45"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    const found = settingsToFind({ factory: { paused: false, poll_seconds: 45, feedback_seconds: 900, max_runs: 45, max_gates: 3, model: "sonnet", effort: "medium" }, machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" });
    const rows = search([...destinations(numbered, commands), ...settingRows(found)], "45");
    expect(rows.map((d) => [d.title, d.kind === "setting" && d.loose === true])).toEqual([
      ["bump to 45 / opus", false],
      ["New shell in bump to 45", false],
      ["Runs at once", true],
      ["Look for issues every", true],
    ]);
  });
});

describe("issue and pull request numbers", () => {
  const headings: Record<Column, string> = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
  const projects = [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }];
  const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
  const built = card({ issue: 1285, prUrl: "https://github.com/o/r/pull/1300" });
  const manual = card({ key: "w9", kind: "manual", column: "merge", title: "tidy the readme", prUrl: "https://github.com/o/r/pull/77" });
  const loose = card({ key: "w8", kind: "manual", title: "no numbers here" });
  const flow = (...cards: FlowCard[]) => ({ cards, projects, headings });
  const titles = (found: Destination[]) => found.map((d) => d.title);

  it("lists a card with an issue or a pull request under its number, with its project, column and pull request beside it", () => {
    const cards = destinations([], [], flow(built, manual, loose)).filter((d) => d.kind === "card");
    expect(cards.map((d) => [d.key, d.title, d.kind === "card" && d.subtitle])).toEqual([
      ["card:o__r__1285__1", "#1285 jump to an issue", "demo · Building · PR #1300"],
      ["card:w9", "#77 tidy the readme", "demo · Ready for merge"],
    ]);
  });

  it.each([["1285"], ["#1285"], ["1300"], ["#1300"]])("finds a card by its issue or pull request number: %s", (query) => {
    expect(titles(search(destinations([], [], flow(built, manual)), query))).toEqual(["#1285 jump to an issue"]);
  });

  it("matches a card's number only whole, so 12 does not find card #1285", () => {
    const all = destinations([], [], flow(built));
    expect(search(all, "12")).toEqual([]);
    expect(search(all, "#128")).toEqual([]);
  });

  it("finds a card by the words of its title and its project name", () => {
    const all = destinations([], [], flow(built, manual));
    expect(titles(search(all, "readme demo"))).toEqual(["#77 tidy the readme"]);
    expect(titles(search(all, "1285 jump"))).toEqual(["#1285 jump to an issue"]);
    expect(search(all, "1285 readme")).toEqual([]);
  });

  it("shows no card for an empty query", () => {
    expect(search(destinations([], [], flow(built, manual)), "  ")).toEqual([]);
  });

  it("puts card rows before every other group when the query has a number, and keeps commands first otherwise", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const go: Command = { key: "jump", title: "Jump 1285", group: "Do", about: "", run: () => {} };
    const all = destinations(fleet(records, settings()), [go], flow({ ...built, title: "fac jump" }));
    expect(search(all, "1285").map((d) => d.kind)).toEqual(["card", "command", "terminal", "shell"]);
    expect(search(all, "jump").map((d) => d.kind)).toEqual(["command", "card"]);
  });

  it("finds the terminals of a factory run by its issue and its pull request, with or without #", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const statuses = factoryStatus("p1", { o__r__1285__1: ["w1"] });
    statuses.p1.runs[0] = { ...statuses.p1.runs[0], pr_url: "https://github.com/o/r/pull/1300" };
    const all = destinations(withFactory(fleet(records, settings()), statuses));
    for (const query of ["#1285", "1285", "#1300", "1300"]) expect(search(all, query).map((d) => d.key), query).toContain("t1");
  });
});

describe("settled sessions in the palette", () => {
  const NOW = 1_800_000_000_000;
  const DAY = 24 * 60 * 60 * 1000;
  const talked = (owner: string, id: string, w: string, t: string, state: "failed" | "finished", since: number, extra: { name?: string; version?: number; model?: string } = {}): AnyRecord => {
    const r = session(owner, id, w, t, state, { since, name: extra.name, version: extra.version, model: extra.model });
    return { ...r, body: { ...r.body, conversation: `c-${id}` } } as AnyRecord;
  };
  const records = () => [
    sample(ME, 1),
    sample(OTHER, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working"),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    talked(ME, "s5", "w1", "t5", "failed", NOW - 2 * DAY, { version: 3 }),
    terminal(ME, "t6", "w1", "exited", { deleted: true }),
    talked(ME, "s6", "w1", "t6", "finished", NOW - 3 * 60 * 60 * 1000, { version: 7, name: "auth spike", model: "sonnet" }),
    workspace(OTHER, "w2", "tidy readme", { deleted: true }),
    terminal(OTHER, "t7", "w2", "exited", { deleted: true }),
    talked(OTHER, "s7", "w2", "t7", "finished", NOW - 5 * 60 * 1000),
  ];
  const view = (online?: string[], at = NOW) =>
    fleet(records(), settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "mini", address: "b", key: "" }] }), {}, online, undefined, { now: at });

  it("lists each settled session after the live terminals, newest record first per machine, by its name, with its workspace and model below and how long ago it ended apart", () => {
    const all = destinations(view(), [], undefined, NOW);
    expect(all.map((d) => d.title)).toEqual(["fix login / opus", "auth spike", "fix login", "tidy readme", "New shell in fix login"]);
    expect(all[1]).toMatchObject({ kind: "settled", key: "settled:s6", terminal: "t6", machine: "studio", unreachable: false, subtitle: "fix login · sonnet", ago: "3h ago" });
    expect(all[2]).toMatchObject({ subtitle: "opus", ago: "2d ago" });
  });

  it("says below a settled entry that its workspace was archived", () => {
    const all = destinations(view(), [], undefined, NOW);
    expect(all.find((d) => d.key === "settled:s7")).toMatchObject({ title: "tidy readme", subtitle: "opus · workspace archived", ago: "5m ago" });
  });

  it("never says Failed on a settled entry, though its session ended failed", () => {
    const failed = destinations(view(), [], undefined, NOW).find((d) => d.key === "settled:s5");
    expect(JSON.stringify(failed)).not.toMatch(/Failed/i);
  });

  it("keeps the settled entries for an empty query, and finds one by its name, workspace, model or machine", () => {
    const all = destinations(view(), [], undefined, NOW);
    expect(search(all, "").filter((d) => d.kind === "settled")).toHaveLength(3);
    expect(search(all, "auth").map((d) => d.key)).toEqual(["settled:s6"]);
    expect(search(all, "login sonnet").map((d) => d.key)).toEqual(["settled:s6"]);
    expect(search(all, "mini").map((d) => d.key)).toEqual(["settled:s7"]);
  });

  it("marks an entry whose owner is unreachable", () => {
    const all = destinations(view([ME]), [], undefined, NOW);
    expect(all.find((d) => d.key === "settled:s7")).toMatchObject({ unreachable: true });
    expect(all.find((d) => d.key === "settled:s6")).toMatchObject({ unreachable: false });
  });

  it("drops an entry once its 7 days have passed", () => {
    const later = NOW + 5 * DAY + 1;
    expect(destinations(view(undefined, later), [], undefined, later).filter((d) => d.kind === "settled").map((d) => d.key)).toEqual(["settled:s6", "settled:s7"]);
  });
});

describe("a gate's settled sessions in the palette", () => {
  const NOW = 1_800_000_000_000;
  const judged = (id: string, run: string, part: string, name?: string, w = "w1"): AnyRecord[] => {
    const r = session(ME, id, w, `t-${id}`, "finished", { since: NOW - 60_000, name });
    return [terminal(ME, `t-${id}`, w, "exited", { deleted: true }), { ...r, body: { ...r.body, conversation: `c-${id}`, gate: { run, k: 1, part, head: "68a0f0c" } } } as AnyRecord];
  };
  const run = "original-solutions__foundry__3001__1";
  const all = () =>
    destinations(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/3001-1-g1", { deleted: true }),
          ...judged("s1", run, "criteria"),
          ...judged("s2", run, "review"),
          ...judged("s3", run, "council", "shipping risk"),
          ...judged("s4", "original-solutions__foundry__ENG-7__1", "unknown", undefined, "w2"),
          workspace(ME, "w2", "fac/ENG-7-1-g1", { deleted: true }),
        ],
        settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }] }),
        {},
        undefined,
        undefined,
        { now: NOW },
      ),
      [],
      undefined,
      NOW,
    );
  const found = (query: string) => search(all(), query).filter((d) => d.kind === "settled").map((d) => d.key.slice("settled:".length)).sort();

  it("lists none while the search is empty", () => {
    expect(all().filter((d) => d.kind === "settled")).toHaveLength(4);
    expect(found("")).toEqual([]);
  });

  it.each([
    ["3001", ["s1", "s2", "s3"]],
    ["#3001", ["s1", "s2", "s3"]],
    ["gate", ["s1", "s2", "s3", "s4"]],
    ["criteria", ["s1"]],
    ["review", ["s2"]],
    ["council", ["s3"]],
    ["shipping risk", ["s3"]],
    ["ENG-7", ["s4"]],
  ])("finds them by %s", (query, ids) => {
    expect(found(query)).toEqual(ids);
  });

  it("reads the gate's issue and the part, with the seat, its workspace and its model below", () => {
    const row = (id: string) => all().find((d) => d.key === `settled:${id}`);
    expect(row("s1")).toMatchObject({ title: "gate #3001 · criteria", subtitle: "fac/3001-1-g1 · opus · workspace archived" });
    expect(row("s3")).toMatchObject({ title: "gate #3001 · council", subtitle: "shipping risk · fac/3001-1-g1 · opus · workspace archived" });
    expect(row("s4")).toMatchObject({ title: "gate ENG-7" });
  });
});

describe("GitHub rows", () => {
  const headings: Record<Column, string> = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
  const projects = [
    { id: "p1", name: "demo", repo: "https://github.com/o/r" },
    { id: "p2", name: "other", repo: "https://github.com/o/s" },
  ];
  const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "fac jump", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, issue: 1285, prUrl: "https://github.com/o/r/pull/1300", ...extra });
  const flow = (...cards: FlowCard[]) => ({ cards, projects, headings });
  const item = (extra: Partial<FoundIssue>): FoundIssue => ({ project: "p1", number: 1285, title: "jump to an issue", url: "https://github.com/o/r/issues/1285", kind: "issue", state: "open", ...extra });
  const keys = (found: Destination[]) => found.map((d) => d.key);

  it("titles a found row with its number and title, and says its project, its kind and its state under it", () => {
    const rows = foundRows(
      [
        item({ number: 1289, title: "the palette finds work", state: "closed" }),
        item({ number: 1290, project: "p2", title: "an open issue" }),
        item({ number: 1485, kind: "pull_request", title: "open one" }),
        item({ number: 1486, kind: "pull_request", title: "draft one", draft: true }),
        item({ number: 1487, kind: "pull_request", title: "closed one", state: "closed" }),
        item({ number: 1488, kind: "pull_request", title: "merged one", state: "merged" }),
      ],
      projects,
    );
    expect(rows.map((d) => [d.kind, d.title, d.kind === "found" && d.subtitle])).toEqual([
      ["found", "#1289 the palette finds work", "demo · Issue · Closed"],
      ["found", "#1290 an open issue", "other · Issue · Open"],
      ["found", "#1485 open one", "demo · Pull request · Open"],
      ["found", "#1486 draft one", "demo · Pull request · Draft"],
      ["found", "#1487 closed one", "demo · Pull request · Closed"],
      ["found", "#1488 merged one", "demo · Pull request · Merged"],
    ]);
    expect(rows[0]).toMatchObject({ kind: "found", item: { url: "https://github.com/o/r/issues/1285" } });
  });

  it("drops a found item a shown card has as its issue, and keeps one for a card in another project", () => {
    const all = destinations([], [], flow(card({})));
    const found = foundRows([item({}), item({ project: "p2" })], projects);
    expect(search(all, "1285", { found }).map((d) => [d.kind, d.key])).toEqual([
      ["card", "card:o__r__1285__1"],
      ["found", found[1].key],
    ]);
  });

  it("drops a found item a shown card has as its pull request", () => {
    const all = destinations([], [], flow(card({})));
    const found = foundRows([item({ number: 1300, kind: "pull_request" }), item({ number: 1300, kind: "pull_request", project: "p2" })], projects);
    expect(search(all, "1300", { found }).map((d) => d.kind)).toEqual(["card", "found"]);
    expect(search(all, "1300", { found }).at(-1)?.key).toBe(found[1].key);
  });

  it("keeps a found item when no shown card has it, as when the filter hides the card", () => {
    const all = destinations([], [], flow(card({})));
    const found = foundRows([item({})], projects);
    expect(keys(search(all, "1285", { found, project: "p2" }))).toEqual([found[0].key]);
  });

  it("puts card rows, then GitHub rows, before everything else for a number, and GitHub rows last of all otherwise", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const go: Command = { key: "jump", title: "Jump fac 1285", group: "Do", about: "", run: () => {} };
    const all = destinations(fleet(records, settings()), [go], flow(card({})));
    const found = foundRows([item({ project: "p2" })], projects);
    expect(search(all, "1285", { found }).map((d) => d.kind)).toEqual(["card", "found", "command", "terminal", "shell"]);
    expect(search(all, "fac", { found }).map((d) => d.kind)).toEqual(["command", "terminal", "shell", "card", "found"]);
  });

  it("shows a card row under a project filter only for its own project, and under a state filter only for Open", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const go: Command = { key: "jump", title: "Jump fac 1285", group: "Do", about: "", run: () => {} };
    const all = destinations(fleet(records, settings()), [go], flow(card({})));
    const kinds = (narrow: { project?: string; state?: "open" | "closed" | "merged" }) => search(all, "1285", narrow).map((d) => d.kind);
    expect(kinds({})).toEqual(["card", "command", "terminal", "shell"]);
    expect(kinds({ project: "p1" })).toEqual(["card", "command", "terminal", "shell"]);
    expect(kinds({ project: "p2" })).toEqual(["command", "terminal", "shell"]);
    expect(kinds({ state: "open" })).toEqual(["card", "command", "terminal", "shell"]);
    expect(kinds({ state: "closed" })).toEqual(["command", "terminal", "shell"]);
    expect(kinds({ state: "merged" })).toEqual(["command", "terminal", "shell"]);
    expect(kinds({ project: "p1", state: "merged" })).toEqual(["command", "terminal", "shell"]);
  });
});

describe("the work under way on an issue or pull request", () => {
  const headings: Record<Column, string> = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
  const projects = [
    { id: "p1", name: "demo", repo: "https://github.com/o/r" },
    { id: "p2", name: "other", repo: "https://github.com/o/s" },
  ];
  const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you"), terminal(ME, "t2", "w1")];
  const fleetOf = () => fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }] }));
  const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", issue: 1285, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
  const working = () => {
    const machine = fleetOf()[0];
    return card({ workspaces: [{ workspace: machine.workspaces[0], machine }], lead: { kind: "session", terminal: "t1", session: "s1", state: "waiting_for_you", workspace: "w1" } });
  };
  const flow = (...cards: FlowCard[]) => ({ cards, projects, headings });
  const item = (extra: Partial<FoundIssue>): FoundIssue => ({ project: "p1", number: 1285, title: "jump to an issue", url: "https://github.com/o/r/issues/1285", kind: "issue", state: "open", ...extra });

  it("gives a card its lead terminal's row, path and machine", () => {
    const [found] = destinations([], [], flow(working())).filter((d) => d.kind === "card");
    expect(found).toMatchObject({ machine: "studio", doing: { path: "fac/1285-1 / opus", row: { terminal: "t1", glyph: "waiting", label: "Needs you" } } });
  });

  it("gives a card with no terminal open no work", () => {
    const [found] = destinations([], [], flow(card({}))).filter((d) => d.kind === "card");
    expect(found).toMatchObject({ machine: "" });
    expect(found.kind === "card" && found.doing).toBeUndefined();
  });

  it("finds a hand-made workspace's card by the issue its branch names", () => {
    const manual = card({ key: "w9", kind: "manual", issue: undefined, title: "t3/1290 fix", workspaces: [{ workspace: fleet([sample(ME, 1), workspace(ME, "w9", "t3/1290 fix")], settings())[0].workspaces[0] }] });
    expect(search(destinations([], [], flow(manual)), "1290").map((d) => d.title)).toEqual(["#1290 t3/1290 fix"]);
  });

  it("lists a GitHub result as the card of the work on it when the typed words find only the result", () => {
    const all = destinations([], [], flow(card({ title: "fac jump" })));
    const found = foundRows([item({}), item({ number: 1290, title: "another issue" })], projects, true);
    expect(search(all, "issue", { found }).map((d) => [d.kind, d.key])).toEqual([
      ["card", "card:o__r__1285__1"],
      ["found", found[1].key],
    ]);
  });

  it("lists that card once, beside the cards the words found, when GitHub finds its issue and its pull request", () => {
    const all = destinations([], [], flow(card({ title: "fac jump", prUrl: "https://github.com/o/r/pull/1300" }), card({ key: "o__r__1286__1", issue: 1286, title: "issue words" })));
    const found = foundRows([item({}), item({ number: 1300, kind: "pull_request" })], projects, true);
    expect(search(all, "issue", { found }).map((d) => d.key)).toEqual(["card:o__r__1286__1", "card:o__r__1285__1"]);
  });

  it("says an open result has no work on the Flow board only when the board was read and holds no card for it", () => {
    const states = (checked: boolean) => foundRows([item({}), item({ number: 2, state: "closed" }), item({ number: 3, kind: "pull_request", draft: true })], projects, checked).map((d) => d.kind === "found" && d.free);
    expect(states(true)).toEqual([true, undefined, true]);
    expect(states(false)).toEqual([undefined, undefined, undefined]);
  });

  it("keeps a result whose card a filter hides, without saying nothing works on it", () => {
    const all = destinations([], [], flow(card({})));
    const found = foundRows([item({})], projects, true);
    const kept = search(all, "1285", { found, project: "p2" });
    expect(kept.map((d) => [d.kind, d.key, d.kind === "found" && d.free])).toEqual([["found", found[0].key, undefined]]);
  });

  describe("one piece of work lists once", () => {
    const listed = (query: string, extra: Partial<FlowCard> = {}) => nest(search(destinations(fleetOf(), [], flow({ ...working(), ...extra })), query));

    it("puts a card its terminals match under them, last, so a number lists its work as one block where the card stood", () => {
      const shown = listed("1285");
      expect(shown.map((d) => d.key)).toEqual(["t1", "t2", "card:o__r__1285__1", "new-shell:w1"]);
      expect(shown.map((_, i) => joined(shown, i))).toEqual([false, true, true, false]);
      expect(under(shown, 2)).toBe("Flow card");
      expect(shown.map((d) => section(d))).toEqual(["Needs you", "Needs you", "Needs you", "New shell"]);
      expect(tally(shown).get("Needs you")).toBe(1);
      expect(tally(shown).has("Issues and pull requests")).toBe(false);
    });

    it("moves the card up to its terminals when the typed words list the terminals first", () => {
      const shown = listed("fac", { title: "fac jump" });
      expect(shown.map((d) => d.key)).toEqual(["t1", "t2", "card:o__r__1285__1", "new-shell:w1"]);
    });

    it("leaves a card on its own under Issues and pull requests when none of its terminals is listed", () => {
      const shown = listed("jump");
      expect(shown.map((d) => d.key)).toEqual(["card:o__r__1285__1"]);
      expect(section(shown[0])).toBe("Issues and pull requests");
      expect(joined(shown, 0)).toBe(false);
    });

    it("leaves a list with no card as it was", () => {
      const all = destinations(fleetOf());
      const shown = search(all, "fac");
      expect(nest(shown)).toBe(shown);
    });
  });
});

describe("the model version a session ran, in the palette", () => {
  const NOW = 1_800_000_000_000;
  const gone = session(ME, "s2", "w2", "t2", "finished", { since: NOW - 60_000, ran_model: "claude-opus-5-6" });
  const all = () =>
    destinations(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fix login"),
          terminal(ME, "t1", "w1", "running"),
          session(ME, "s1", "w1", "t1", "working", { ran_model: "claude-opus-5-6" }),
          workspace(ME, "w2", "tidy readme"),
          terminal(ME, "t2", "w2", "exited", { deleted: true }),
          { ...gone, body: { ...gone.body, conversation: "c2" } } as AnyRecord,
          workspace(ME, "w3", "far away"),
          terminal(ME, "t3", "w3", "running"),
          session(ME, "s3", "w3", "t3", "working", { model: "sonnet" }),
        ],
        settings(),
        {},
        undefined,
        undefined,
        { now: NOW },
      ),
      [],
      undefined,
      NOW,
    );

  it.each(["opus", "opus 5.6", "claude-opus-5-6"])("finds the live session and the settled one by %s", (query) => {
    expect(
      search(all(), query)
        .map((d) => d.key)
        .sort(),
    ).toEqual(["settled:s2", "t1"]);
  });

  it("is in a live session's title and under a settled one's", () => {
    expect(all().find((d) => d.key === "t1")).toMatchObject({ title: "fix login / opus 5.6" });
    expect(all().find((d) => d.key === "settled:s2")).toMatchObject({ subtitle: "opus 5.6" });
  });
});
