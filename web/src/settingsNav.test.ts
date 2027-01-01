import { describe, expect, it } from "vitest";
import type { FactorySettings, Lesson, MachineHeld, MachineSample, Project, Schedule } from "./api";
import type { MachineView } from "./fleet";
import type { AccountRecord, AwaySettings } from "./generated/wire";
import { gateView } from "./review-gate-fixtures";
import { categories, categoryOf, movedToBrowser, navEntries, watchingLine, type NavEntry, type NavInput } from "./settingsNav";

const factory: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" };
const projects: Project[] = ["a", "b", "c"].map((id) => ({ id, name: id, repo: `https://github.com/o/${id}` }));

const sample = (extra: Partial<MachineSample> = {}): MachineSample => ({ load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null, ...extra });
const machine = (id: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name: id, listed: true, status: "online", sample: sample(), workspaces: [], ...extra });

const input = (extra: Partial<NavInput> = {}): NavInput => ({
  factory,
  projects,
  machines: [machine("m1"), machine("m2"), machine("m3")],
  notify: { cards: true, desktop: false, away: true },
  theme: "dark",
  ...extra,
});

const entries = (extra?: Partial<NavInput>) => navEntries(input(extra)).flatMap((g) => g.entries);
const entry = (category: NavEntry["category"], extra?: Partial<NavInput>) => entries(extra).find((e) => e.category === category)!;

describe("navEntries and the AI accounts", () => {
  const account = (owner: string, email: string, status: AccountRecord["status"] = "ready", extra: Partial<AccountRecord> = {}): AccountRecord => ({
    id: `${owner}-${email}`,
    owner,
    provider: "claude",
    identity: `org/${email}`,
    email,
    directory: `/h/accounts/${email}`,
    status,
    ...extra,
  });

  it("names the provider in use, and badges how many identities are at their limit", () => {
    const accounts = [
      account("m1", "alex@acme.dev"),
      account("m2", "alex@acme.dev"),
      account("m1", "alex.personal@gmail.com", "at_limit", { at_limit: { session: "s1", name: "fix-login-redirect" } }),
      account("m2", "alex.personal@gmail.com"),
      account("m2", "ci@acme.dev", "signed_out"),
      account("m1", "old@example.com", "at_limit"),
    ];
    const accountSettings = { providers: { claude: { order: ["org/alex@acme.dev"], disabled: ["org/old@example.com"] } } };
    expect(entry("accounts", { accounts, accountSettings })).toMatchObject({ summary: "Claude", badges: [{ text: "1 at limit", tone: "warn" }] });
  });

  it("has no badge when no identity is at its limit", () => {
    expect(entry("accounts", { accounts: [account("m1", "a@x.dev"), account("m2", "a@x.dev")] })).toEqual({ category: "accounts", label: "AI accounts", summary: "Claude" });
  });

  it("names Antigravity while a machine is signed in to it", () => {
    expect(entry("accounts", { accounts: [account("m1", "a@x.dev")], antigravity: true }).summary).toBe("Claude · Antigravity");
    expect(entry("accounts", { antigravity: true }).summary).toBe("Antigravity");
  });

  it("does not name the provider of a removed identity or a removed record", () => {
    const accounts = [account("m1", "b@x.dev"), account("m1", "c@x.dev", "ready", { removed: true })];
    expect(entry("accounts", { accounts, accountSettings: { providers: { claude: { removed: ["org/b@x.dev"] } } } }).summary).toBe("None");
  });

  it("summarises AI accounts as None when no account is signed in anywhere", () => {
    expect(entry("accounts", { accounts: [] }).summary).toBe("None");
    expect(entry("accounts").summary).toBe("None");
  });
});

describe("director", () => {
  it("says running, or off while Pause is on", () => {
    const director = { needs_info: "draft" as const, stuck_retry: "send" as const, answers_per_issue: 2, paused: false };
    expect(entry("director", { director }).summary).toBe("running");
    expect(entry("director", { director: { ...director, paused: true } }).summary).toBe("off");
  });

  it("reads a fleet that never saved it as the defaults", () => {
    expect(entry("director").summary).toBe("running");
  });
});

describe("council", () => {
  it("follows Director in the Intelligence group, labelled Council", () => {
    const intelligence = navEntries(input()).find((g) => g.title === "Intelligence")!.entries;
    const at = intelligence.findIndex((e) => e.category === "council");
    expect(intelligence[at - 1].category).toBe("director");
    expect(intelligence[at].label).toBe("Council");
  });

  it("summarises Council as each seat's own model in lens order, with Factory's for a seat with none", () => {
    expect(entry("council", { council: { correctness: { model: "opus" }, intent: { model: "sonnet" } } }).summary).toBe("opus · Factory's · sonnet");
    expect(entry("council", { council: { correctness: { effort: "low" }, shipping_risk: { model: "fable", effort: "max" }, intent: {} } }).summary).toBe("Factory's · fable · Factory's");
  });

  it("names the agent and model a seat runs on, not the Claude model stored beside them", () => {
    const council = {
      correctness: { model: "opus", agent: { provider: "grok", model: "grok-4.5", effort: "high" } },
      shipping_risk: { agent: { provider: "antigravity", model: "gemini-3.6-pro" } },
      intent: { model: "sonnet", codex: { model: "gpt-5.6-codex", effort: "xhigh" } },
    } as const;
    expect(entry("council", { council }).summary).toBe("Grok grok-4.5 · Antigravity gemini-3.6-pro · Codex gpt-5.6-codex");
    expect(entry("council", { council: { intent: council.shipping_risk } }).summary).toBe("Factory's · Factory's · Antigravity gemini-3.6-pro");
  });

  it("summarises a list of seats in its own order, whatever its length", () => {
    const seats = [{ lens: "intent", model: "fable" }, { lens: "correctness" }, { lens: "correctness", codex: { model: "gpt-5.6-sol", effort: "high" } }, { lens: "correctness", model: "opus" }] as const;
    expect(entry("council", { council: { seats: [...seats] } }).summary).toBe("fable · Factory's · Codex gpt-5.6-sol · opus");
    expect(entry("council", { council: { seats: [{ lens: "intent" }] } }).summary).toBe("Factory's model");
  });

  it("counts the voting members once there are any", () => {
    expect(entry("council", { council: { members: [{}], correctness: { model: "opus" } } }).summary).toBe("1 voting member");
    expect(entry("council", { council: { members: [{}, { model: "sonnet" }] } }).summary).toBe("2 voting members");
    expect(entry("council", { council: { members: [], correctness: { model: "opus" } } }).summary).toBe("opus · Factory's · Factory's");
  });

  it("reads Factory's model when no seat has a model of its own", () => {
    expect(entry("council").summary).toBe("Factory's model");
    expect(entry("council", { council: {} }).summary).toBe("Factory's model");
    expect(entry("council", { council: { correctness: { effort: "high" }, shipping_risk: {} } }).summary).toBe("Factory's model");
  });
});

describe("navEntries", () => {
  it("groups the categories by what a person comes to do", () => {
    const groups = navEntries(input());
    expect(groups.map((g) => [g.title, g.entries.map((e) => e.category)])).toEqual([
      ["Operations", ["factory", "projects", "schedules", "machines"]],
      ["Intelligence", ["accounts", "skills", "director", "council"]],
      ["Review Gates", ["review-gate"]],
      ["Integrations", ["credentials", "vims"]],
      ["Personal", ["browser", "labs"]],
    ]);
    expect(entries().map((e) => e.label)).toEqual(["Factory", "Projects", "Schedules", "Machines", "AI accounts", "Skills", "Director", "Council", "Review Gate", "Credentials", "Vims", "This browser", "Labs"]);
  });

  it("summarises the Review Gate with the personas that are on, and nothing before they are read", () => {
    expect(entry("review-gate").summary).toBeUndefined();
    expect(entry("review-gate", { reviewGate: gateView() }).summary).toBe("10 of 11 personas");
  });

  it("says Labs holds experimental features", () => {
    expect(entry("labs").summary).toBe("Experimental features");
  });

  it("summarises Factory as its model, effort, runs and gates, and nothing before the settings are read", () => {
    expect(entry("factory").summary).toBe("opus · high · 3 runs · 2 gates");
    expect(entry("factory", { factory: undefined }).summary).toBeUndefined();
  });

  it("badges the Factory entry with what is left to do in its Status, and nothing when there is none", () => {
    expect(entry("factory", { factoryTodo: 2 })).toMatchObject({ summary: "opus · high · 3 runs · 2 gates", badges: [{ text: "2 to do", tone: "warn" }] });
    expect(entry("factory", { factoryTodo: 0 }).badges).toBeUndefined();
    expect(entry("factory").badges).toBeUndefined();
  });

  it("summarises Projects as how many, and how many are stopped with the count as a badge", () => {
    expect(entry("projects")).toEqual({ category: "projects", label: "Projects", summary: "3 projects" });
    expect(entry("projects", { projects: projects.slice(0, 1), stopped: 0 }).summary).toBe("1 project");
    expect(entry("projects", { stopped: 2 })).toMatchObject({ summary: "3 projects · 2 stopped", badges: [{ text: "2", says: "2 stopped", tone: "err" }] });
  });

  describe("schedules", () => {
    const schedule = (id: string, when: Schedule["when"] = { every: "day", hour: 9, minute: 0 }, paused = false): Schedule => ({ id, project: "a", base: "", name: id, model: "opus", prompt: "x", when, zone: "UTC", paused, armed: 0, fired: null });
    const held = (...all: Schedule[]) => Object.fromEntries(all.map((s) => [s.id, s]));
    const weekly: Schedule["when"] = { every: "week", day: "mon", hour: 8, minute: 0 };
    const weekdays: Schedule["when"] = { every: "weekday", hour: 8, minute: 0 };

    it("counts them by how they repeat", () => {
      expect(entry("schedules", { schedules: held(schedule("a"), schedule("b"), schedule("c")) }).summary).toBe("3 daily");
      expect(entry("schedules", { schedules: held(schedule("a", weekly), schedule("b"), schedule("c", weekdays), schedule("d")) }).summary).toBe("2 daily · 1 on weekdays · 1 weekly");
      expect(entry("schedules", { schedules: {} }).summary).toBe("None");
      expect(entry("schedules").summary).toBe("None");
    });

    it.each([
      ["today", "2027-01-01T08:00:00Z", "next 08:00 today"],
      ["tomorrow", "2027-01-02T08:00:00Z", "next 08:00 tomorrow"],
      ["a later day", "2027-01-04T08:30:00Z", "next 08:30 Mon"],
    ])("adds the next run, %s", (_name, at, says) => {
      const nextRun = { at: Date.parse(at), zone: "UTC" };
      expect(entry("schedules", { schedules: held(schedule("a")), nextRun, now: Date.parse("2027-01-01T07:00:00Z") }).summary).toBe(`1 daily · ${says}`);
    });

    it("reads the next run's day in the schedule's own zone", () => {
      const nextRun = { at: Date.parse("2027-01-01T22:00:00Z"), zone: "Australia/Brisbane" };
      expect(entry("schedules", { schedules: held(schedule("a")), nextRun, now: Date.parse("2027-01-01T07:00:00Z") }).summary).toBe("1 daily · next 08:00 tomorrow");
    });

    it("badges how many are paused", () => {
      expect(entry("schedules", { schedules: held(schedule("a"), schedule("b", weekly, true)) })).toMatchObject({ summary: "1 daily · 1 weekly", badges: [{ text: "1 paused", tone: "warn" }] });
      expect(entry("schedules", { schedules: held(schedule("a")) }).badges).toBeUndefined();
    });
  });

  it("summarises Skills as how many distinct hub names the machines hold, or None when no machine has a hub", () => {
    const hub = (...names: string[]) => names.map((name) => ({ name, description: "d" }));
    const has = (h?: ReturnType<typeof hub>): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, ...(h && { hub: h }) });
    expect(entry("skills", { held: { m1: has(hub("review", "lint")), m2: has(hub("lint", "docs")) } }).summary).toBe("3 skills");
    expect(entry("skills", { held: { m1: has(hub("review")), m2: has() } }).summary).toBe("1 skill");
    expect(entry("skills", { held: { m1: has(hub()) } }).summary).toBe("0 skills");
    expect(entry("skills", { held: { m1: has(), m2: has() } }).summary).toBe("None");
    expect(entry("skills").summary).toBe("None");
  });

  it("badges Skills with every held lesson, whatever its skill and its exported mark", () => {
    const held = { m1: { logins: [], skill: false, default: null, gateway: null, vims: null, hub: Array.from({ length: 14 }, (_, n) => ({ name: `ns${n}`, description: "d" })) } };
    const lesson = (id: string, skillName: string, exported = false): Lesson => ({ id, skill: skillName, text: "- t", session: "x", project: null, at: 1, exported });
    const lessons = (...all: Lesson[]) => Object.fromEntries(all.map((l) => [l.id, l]));
    expect(entry("skills", { held, lessons: lessons(lesson("1", "ns0"), lesson("2", "ns0"), lesson("3", "ns1"), lesson("4", "ns1", true), lesson("5", "gone")) })).toMatchObject({
      summary: "14 skills",
      badges: [{ text: "5 new", says: "5 new lessons", tone: "new" }],
    });
    expect(entry("skills", { held, lessons: lessons(lesson("4", "ns1", true)) }).badges).toEqual([{ text: "1 new", says: "1 new lesson", tone: "new" }]);
    expect(entry("skills", { held, lessons: lessons() }).badges).toBeUndefined();
  });

  it("summarises Machines as how many, and Vims while a login is set", () => {
    const vims = (login: string) => ({ vims: { kind: "vims" as const, login, vcpu_limit: 4 } });
    expect(entry("machines")).toEqual({ category: "machines", label: "Machines", summary: "3 machines" });
    expect(entry("machines", { machines: [machine("m1")], host: vims("bot") }).summary).toBe("1 machine · Vims");
    expect(entry("machines", { host: vims(" ") }).summary).toBe("3 machines");
  });

  it("lists Credentials first in Integrations, with what it holds as its summary", () => {
    expect(entry("credentials")).toEqual({ category: "credentials", label: "Credentials", summary: "Services and tokens" });
    expect(categoryOf("credentials")).toBe("credentials");
  });

  it("lists Vims as an entry of its own with its summary built from host:vims", () => {
    expect(entry("vims", { host: { vims: { kind: "vims", login: "bot", vcpu_limit: 4 } } })).toEqual({ category: "vims", label: "Vims", summary: "4 vCPU" });
    expect(entry("vims").summary).toBe("8 vCPU");
  });

  it("lists every category once, in the order the pages of Jump to have", () => {
    expect(entries().map((e) => ({ category: e.category, label: e.label }))).toEqual(categories);
  });

  it("opens the Vims page at the address the Integrations page had, and Factory at one there is no page for", () => {
    expect(categoryOf("integrations")).toBe("vims");
    expect(categoryOf("plugins")).toBe("factory");
    expect(categoryOf("nowhere")).toBe("factory");
  });

  it("opens This browser at the names its sections and When nobody is watching have", () => {
    for (const name of ["browser", "notifications", "appearance", "keyboard", "watching"]) expect(categoryOf(name)).toBe("browser");
  });

  it("opens Factory at a name every object has", () => {
    expect(categoryOf("constructor")).toBe("factory");
    expect(movedToBrowser.get("constructor")).toBeUndefined();
  });

  it("sums up This browser as its notifications, its theme and its keys", () => {
    expect(entry("browser").summary).toBe("notifications · dark · keys");
    expect(entry("browser", { theme: "light" }).summary).toBe("notifications · light · keys");
    expect(entry("browser", { theme: "system" }).summary).toBe("notifications · system · keys");
  });

  it("says notifications off only when all three switches are off", () => {
    const off = { cards: false, desktop: false, away: false };
    expect(entry("browser", { notify: off }).summary).toBe("notifications off · dark · keys");
    for (const on of ["cards", "desktop", "away"]) expect(entry("browser", { notify: { ...off, [on]: true } }).summary).toBe("notifications · dark · keys");
  });

  describe("the badges on Machines", () => {
    const blank: MachineHeld = { logins: [], skill: true, default: null, gateway: null, vims: null };
    const waiting: MachineHeld = { ...blank, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] };
    const ready = sample({ update_ready: "v0.11.2" });
    const badges = (...machines: MachineView[]) => entry("machines", { machines }).badges;
    const held = (m: MachineView, of: MachineHeld) => entry("machines", { machines: [m], held: { [m.id]: of } }).badges?.map((b) => b.text);

    it("says how many are offline, paused or have an update ready, in words", () => {
      expect(badges(machine("m1", { status: "offline" }), machine("m2"))).toEqual([{ text: "1 offline", tone: "err" }]);
      expect(badges(machine("m1", { paused: true }), machine("m2", { limits: { max_sessions: 0, max_load_per_core: 2, min_free_disk: 1 } }))).toEqual([{ text: "2 paused", tone: "warn" }]);
      expect(badges(machine("m1", { sample: ready }))).toEqual([{ text: "1 update ready", tone: "new" }]);
      expect(badges(machine("m1", { acting: true }))).toBeUndefined();
    });

    it("shows bare counts when more than one applies, each with its words", () => {
      expect(badges(machine("m1", { sample: ready }), machine("m2", { paused: true }), machine("m3", { status: "offline" }), machine("m4", { paused: true }))).toEqual([
        { text: "1", says: "1 offline", tone: "err" },
        { text: "2", says: "2 paused", tone: "warn" },
        { text: "1", says: "1 update ready", tone: "new" },
      ]);
    });

    it("counts a machine once, offline before paused before update ready", () => {
      expect(badges(machine("m1", { status: "offline", paused: true, sample: ready }))).toEqual([{ text: "1 offline", tone: "err" }]);
      expect(badges(machine("m1", { paused: true, acting: true, sample: ready }))).toEqual([{ text: "1 paused", tone: "warn" }]);
    });

    it("counts a waiting agent CLI update as an update ready, but not on a removed machine", () => {
      expect(held(machine("m1"), waiting)).toEqual(["1 update ready"]);
      expect(held(machine("m1", { status: "offline" }), waiting)).toEqual(["1 offline"]);
      expect(held(machine("m1"), blank)).toBeUndefined();
      expect(held(machine("m1", { listed: false }), waiting)).toBeUndefined();
    });
  });
});

describe("unattended work", () => {
  const away: AwaySettings = { digest_at: "07:30", zone: "Europe/Warsaw", notify: [] };
  const three = [machine("m1", { acting: true, rank: 1 }), machine("m2", { rank: 2 }), machine("m3", { rank: 3 })];
  const secrets = (...ids: string[]) => Object.fromEntries(["m1", "m2", "m3"].map((id) => [id, { notify_webhook: ids.includes(id) } as MachineHeld]));
  const line = (extra: Partial<Parameters<typeof watchingLine>[0]>) => watchingLine({ away: undefined, held: undefined, machines: three, ...extra });

  it("says nothing while away was never saved", () => {
    expect(line({ held: secrets("m1", "m2") })).toBeUndefined();
  });

  it("gives the digest time and how many machines hold the webhook", () => {
    expect(line({ away, held: secrets("m1", "m2") })).toBe("digest 07:30 · webhook on 2 of 3");
  });

  it("says no webhook when no machine holds it, or none has said", () => {
    expect(line({ away, held: secrets() })).toBe("digest 07:30 · no webhook");
    expect(line({ away })).toBe("digest 07:30 · no webhook");
  });

  it("says when the acting coordinator is not one of the machines that hold it", () => {
    expect(line({ away, held: secrets("m2") })).toBe("digest 07:30 · webhook on 1 of 3 · not on the coordinator");
    expect(line({ away, held: secrets("m1") })).toBe("digest 07:30 · webhook on 1 of 3");
  });

  it("claims nothing about the coordinator while no machine is acting", () => {
    expect(line({ away, held: secrets("m2"), machines: three.map((m) => ({ ...m, acting: false })) })).toBe("digest 07:30 · webhook on 1 of 3");
  });

  it("counts only the machines in the coordinator order", () => {
    const machines = [three[0], three[1], machine("m3")];
    expect(line({ away, machines, held: secrets("m1", "m3") })).toBe("digest 07:30 · webhook on 1 of 2");
  });

  it("badges This browser while the digest is set and no machine holds the webhook", () => {
    const browser = (extra: Partial<NavInput>) => entry("browser", { machines: three, ...extra }).badges;
    expect(browser({ away, held: secrets() })).toEqual([{ text: "no webhook", tone: "warn" }]);
    expect(browser({ away, held: secrets("m2") })).toBeUndefined();
    expect(browser({ held: secrets() })).toBeUndefined();
  });
});
