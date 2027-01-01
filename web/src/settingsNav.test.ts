import { describe, expect, it } from "vitest";
import type { FactorySettings, Lesson, MachineHeld, MachineSample, Project, ProjectFactory, Schedule } from "./api";
import type { MachineView } from "./fleet";
import type { AccountRecord, AwaySettings } from "./generated/wire";
import { settingsLine } from "./factory";
import { categories, categoryOf, movedToBrowser, navEntries, watchingLine, type NavEntry, type NavInput } from "./settingsNav";

const factory: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" };
const projects: Project[] = ["a", "b", "c"].map((id) => ({ id, name: id, repo: `https://github.com/o/${id}` }));
const on = (login = "bot"): ProjectFactory => ({ on: true, logins: [login], login, paused: false, priority: "normal" });
const off: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };

const sample = (extra: Partial<MachineSample> = {}): MachineSample => ({ load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null, ...extra });
const machine = (id: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name: id, listed: true, status: "online", sample: sample(), workspaces: [], ...extra });

const input = (extra: Partial<NavInput> = {}): NavInput => ({
  factory,
  projects,
  projectFactory: { a: on(), b: on(), c: off },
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

  it("summarises AI accounts as the provider, how many identities are enabled, and how many of them are at their limit", () => {
    const accounts = [
      account("m1", "alex@acme.dev"),
      account("m2", "alex@acme.dev"),
      account("m1", "alex.personal@gmail.com", "at_limit", { at_limit: { session: "s1", name: "fix-login-redirect" } }),
      account("m2", "alex.personal@gmail.com"),
      account("m2", "ci@acme.dev", "signed_out"),
      account("m1", "old@example.com"),
    ];
    const accountSettings = { providers: { claude: { order: ["org/alex@acme.dev"], disabled: ["org/old@example.com"] } } };
    expect(entry("accounts", { accounts, accountSettings }).summary).toBe("Claude · 3 accounts · 1 at limit");
  });

  it("leaves out the at limit count when no identity is at its limit, and counts one identity once", () => {
    expect(entry("accounts", { accounts: [account("m1", "a@x.dev"), account("m2", "a@x.dev")] }).summary).toBe("Claude · 1 account");
  });

  it("does not count a removed identity or a removed record", () => {
    const accounts = [account("m1", "a@x.dev"), account("m1", "b@x.dev"), account("m1", "c@x.dev", "ready", { removed: true })];
    expect(entry("accounts", { accounts, accountSettings: { providers: { claude: { removed: ["org/b@x.dev"] } } } }).summary).toBe("Claude · 1 account");
  });

  it("summarises AI accounts as None when no account is signed in anywhere", () => {
    expect(entry("accounts", { accounts: [] }).summary).toBe("None");
    expect(entry("accounts").summary).toBe("None");
  });
});

describe("director", () => {
  it("summarises Director as the saved values, and a fleet that never saved them as the defaults", () => {
    expect(entry("director").summary).toBe("needs info: off · retry: off · disputed: off · 1 answer per issue");
    expect(entry("director", { director: { needs_info: "off", stuck_retry: "off", answers_per_issue: 3, paused: false } }).summary).toBe("needs info: off · retry: off · disputed: off · 3 answers per issue");
  });

  it("puts paused first when Pause is on", () => {
    expect(entry("director", { director: { needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: true } }).summary).toBe("paused · needs info: off · retry: off · disputed: off · 1 answer per issue");
  });

  it("lists the disputed finding mode after the other two, and reads a fleet that never saved it as off", () => {
    expect(entry("director", { director: { needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "rule" } }).summary).toBe("needs info: off · retry: off · disputed: rule · 1 answer per issue");
    expect(entry("director", { director: { needs_info: "draft", stuck_retry: "off", answers_per_issue: 1, paused: false } }).summary).toBe("needs info: draft · retry: off · disputed: off · 1 answer per issue");
  });

  it("reads each mode as saved, a later build's included", () => {
    expect(entry("director", { director: { needs_info: "draft", stuck_retry: "send", answers_per_issue: 2, paused: false, disputed_finding: "rule" } }).summary).toBe("needs info: draft · retry: send · disputed: rule · 2 answers per issue");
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
      ["Integrations", ["credentials", "plugins", "vims"]],
      ["Personal", ["browser", "labs"]],
    ]);
    expect(entries().map((e) => e.label)).toEqual(["Factory", "Projects", "Schedules", "Machines", "AI accounts", "Skills", "Director", "Council", "Credentials", "Plugins", "Vims", "This browser", "Labs"]);
  });

  it("says Labs holds experimental features", () => {
    expect(entry("labs").summary).toBe("Experimental features");
  });

  it("summarises Factory as settingsLine, and nothing before the settings are read", () => {
    expect(entry("factory").summary).toBe(settingsLine(factory));
    expect(entry("factory", { factory: undefined }).summary).toBeUndefined();
  });

  it("flags the Factory entry with what is left to do in its Status, and nothing when there is none", () => {
    expect(entry("factory", { factoryTodo: 2 }).alert).toBe("2 to do");
    expect(entry("factory", { factoryTodo: 0 }).alert).toBeUndefined();
    expect(entry("factory").alert).toBeUndefined();
    expect(entry("factory", { factoryTodo: 2 }).summary).toBe(settingsLine(factory));
  });

  it("summarises Projects as how many, and on how many the factory is on", () => {
    expect(entry("projects").summary).toBe("3 projects · factory on 2");
    expect(entry("projects", { projects: projects.slice(0, 1), projectFactory: { a: off } }).summary).toBe("1 project · factory on 0");
  });

  it("summarises Schedules as how many the settings hold, and how many of them are paused", () => {
    const schedule = (id: string, paused = false): Schedule => ({
      id,
      project: "a",
      base: "",
      name: id,
      model: "opus",
      prompt: "x",
      when: { every: "day", hour: 9, minute: 0 },
      zone: "UTC",
      paused,
      armed: 0,
      fired: null,
    });
    expect(entry("schedules", { schedules: { s1: schedule("s1"), s2: schedule("s2") } }).summary).toBe("2 schedules");
    expect(entry("schedules", { schedules: { s1: schedule("s1"), s2: schedule("s2", true) } }).summary).toBe("2 schedules · 1 paused");
    expect(entry("schedules", { schedules: { s1: schedule("s1") } }).summary).toBe("1 schedule");
    expect(entry("schedules", { schedules: {} }).summary).toBe("None");
    expect(entry("schedules").summary).toBe("None");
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

  it("adds every held lesson, whatever its skill and its exported mark, to the Skills summary", () => {
    const held = { m1: { logins: [], skill: false, default: null, gateway: null, vims: null, hub: Array.from({ length: 14 }, (_, n) => ({ name: `ns${n}`, description: "d" })) } };
    const lesson = (id: string, skillName: string, exported = false): Lesson => ({ id, skill: skillName, text: "- t", session: "x", project: null, at: 1, exported });
    const lessons = (...all: Lesson[]) => Object.fromEntries(all.map((l) => [l.id, l]));
    expect(entry("skills", { held, lessons: lessons(lesson("1", "ns0"), lesson("2", "ns0"), lesson("3", "ns1"), lesson("4", "ns1", true), lesson("5", "gone")) }).summary).toBe("14 skills · 5 new lessons");
    expect(entry("skills", { held, lessons: lessons(lesson("1", "ns0"), lesson("4", "ns1", true)) }).summary).toBe("14 skills · 2 new lessons");
    expect(entry("skills", { held, lessons: lessons(lesson("4", "ns1", true)) }).summary).toBe("14 skills · 1 new lesson");
    expect(entry("skills", { held, lessons: lessons() }).summary).toBe("14 skills");
  });

  it("summarises Machines as how many, and how many are offline", () => {
    expect(entry("machines", { machines: [machine("m1"), machine("m2"), machine("m3", { status: "offline" })] }).summary).toBe("3 machines · 1 offline");
    expect(entry("machines").summary).toBe("3 machines");
  });

  it("lists Credentials first in Integrations, with what it holds as its summary", () => {
    expect(entry("credentials")).toEqual({ category: "credentials", label: "Credentials", summary: "Services and tokens" });
    expect(categoryOf("credentials")).toBe("credentials");
  });

  it("lists Vims as an entry of its own with its summary built from host:vims, and nothing under Plugins", () => {
    expect(entry("vims", { host: { vims: { kind: "vims", login: "bot", vcpu_limit: 4 } } })).toEqual({ category: "vims", label: "Vims", summary: "bot · 4 vCPU" });
    expect(entry("vims").summary).toBe("8 vCPU");
    expect(entry("plugins")).toEqual({ category: "plugins", label: "Plugins" });
  });

  it("lists every category once, in the order the pages of Jump to have", () => {
    expect(entries().map((e) => ({ category: e.category, label: e.label }))).toEqual(categories);
  });

  it("opens the Plugins page at the address the Integrations page had", () => {
    expect(categoryOf("integrations")).toBe("plugins");
    expect(categoryOf("plugins")).toBe("plugins");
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

  it("lists each machine under Machines with the first chip that applies", () => {
    const machines = [
      machine("m1", { name: "personal-mac", acting: true }),
      machine("m2", { name: "studio-mini", sample: sample({ update_ready: "v0.11.2" }) }),
      machine("m3", { name: "build-box", status: "offline" }),
      machine("m4", { name: "plain" }),
    ];
    expect(entry("machines", { machines }).machines).toEqual([
      { id: "m1", name: "personal-mac", chip: "coordinator" },
      { id: "m2", name: "studio-mini", chip: "update ready" },
      { id: "m3", name: "build-box", chip: "offline" },
      { id: "m4", name: "plain" },
    ]);
  });

  it("lets offline win over update ready, and update ready over coordinator", () => {
    const both = machine("m1", { status: "offline", acting: true, sample: sample({ update_ready: "v0.11.2" }) });
    expect(entry("machines", { machines: [both] }).machines?.[0].chip).toBe("offline");
    const ready = machine("m2", { acting: true, sample: sample({ update_ready: "v0.11.2" }) });
    expect(entry("machines", { machines: [ready] }).machines?.[0].chip).toBe("update ready");
  });

  describe("a waiting agent CLI update", () => {
    const blank: MachineHeld = { logins: [], skill: true, default: null, gateway: null, vims: null };
    const waiting: MachineHeld = { ...blank, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] };
    const pick = (m: MachineView, held: MachineHeld) => entry("machines", { machines: [m], held: { [m.id]: held } }).machines?.[0].chip;

    it("chips the machine update ready, ahead of coordinator and behind offline and paused", () => {
      expect(pick(machine("m1"), waiting)).toBe("update ready");
      expect(pick(machine("m1", { acting: true }), waiting)).toBe("update ready");
      expect(pick(machine("m1", { status: "offline" }), waiting)).toBe("offline");
      expect(pick(machine("m1", { paused: true }), waiting)).toBe("paused");
    });

    it("puts no chip on a machine with nothing waiting, nor on a removed one", () => {
      expect(pick(machine("m1"), blank)).toBeUndefined();
      expect(pick(machine("m1", { listed: false }), waiting)).toBeUndefined();
    });
  });

  describe("machine pause", () => {
    it("chips a paused machine paused, and one whose Max sessions is 0", () => {
      const machines = [machine("m1", { paused: true }), machine("m2", { limits: { max_sessions: 0, max_load_per_core: 2, min_free_disk: 1 } })];
      expect(entry("machines", { machines }).machines?.map((m) => m.chip)).toEqual(["paused", "paused"]);
    });

    it("orders the chips offline, paused, update ready, coordinator", () => {
      const ready = sample({ update_ready: "v0.11.2" });
      const pick = (m: MachineView) => entry("machines", { machines: [m] }).machines?.[0].chip;
      expect(pick(machine("m1", { status: "offline", paused: true, acting: true, sample: ready }))).toBe("offline");
      expect(pick(machine("m1", { paused: true, acting: true, sample: ready }))).toBe("paused");
      expect(pick(machine("m1", { acting: true, sample: ready }))).toBe("update ready");
      expect(pick(machine("m1", { acting: true }))).toBe("coordinator");
    });
  });

  it("lists machines only under Machines", () => {
    expect(entries().filter((e) => e.machines !== undefined).map((e) => e.category)).toEqual(["machines"]);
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
});
