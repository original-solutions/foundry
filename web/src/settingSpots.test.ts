import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactorySettings } from "./api";
import type { CouncilSettings, DirectorSettings } from "./generated/wire";
import type { MachineView } from "./fleet";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import { forgetExperiments, setExperiment } from "./experiments";
import { settingsToFind, spotOn, useSettingsToFind, type Setting } from "./settingSpots";
import { setTheme } from "./theme";

const seatsOn = vi.hoisted(() => ({ antigravity: false }));

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  get ANTIGRAVITY_SEATS_OPEN() {
    return seatsOn.antigravity;
  },
}));

afterEach(() => {
  seatsOn.antigravity = false;
});

const factory: FactorySettings = { paused: false, pool: "defer_bulk", poll_seconds: 45, feedback_seconds: 900, max_runs: 4, max_gates: 3, model: "sonnet", effort: "medium" };

const machine = (id: string, name: string, over: Partial<MachineView> = {}): MachineView =>
  ({ id, name, listed: true, status: "online", workspaces: [], ...over }) as MachineView;

const base = {
  machines: [] as MachineView[],
  notify: { cards: true, desktop: true, away: false },
  desktop: "allowed" as const,
  theme: "dark" as const,
};

const limit = (s: Setting) => !s.href.endsWith("#pause");

const named = (all: Setting[], label: string, where?: string) => all.find((s) => s.label === label && (where === undefined || s.where === where));

describe("settingsToFind", () => {
  it("lists every factory field with the value the factory holds, each opening its row on Settings → Factory", () => {
    const all = settingsToFind({ ...base, factory });
    expect(all.filter((s) => s.where === "Factory").map((s) => [s.label, s.value])).toEqual([
      ["Claim new issues", "on"],
      ["Model", "sonnet"],
      ["Effort", "medium"],
      ["Runs at once", "4"],
      ["Gates at once", "3"],
      ["Hold back", "Issues without priority:high"],
      ["Look for issues every", "45 s"],
      ["Check PRs for feedback every", "15 min"],
      ["Build agent", "Claude"],
    ]);
    expect(named(all, "Look for issues every")?.href).toBe("/settings/factory#poll_seconds");
    expect(named(all, "Look for issues every")?.help).toBe(`From ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds.`);
  });

  it("still lists the factory fields, without values, before the factory settings are known", () => {
    const poll = named(settingsToFind(base), "Look for issues every");
    expect(poll).toBeDefined();
    expect(poll?.value).toBeUndefined();
  });

  it("lists each listed machine's three limits on that machine's page, and No limit where it has none", () => {
    const all = settingsToFind({
      ...base,
      machines: [
        machine("m1", "studio", { limits: { max_sessions: 6, max_load_per_core: 2.5, min_free_disk: 20e9 } }),
        machine("m2", "mini"),
        machine("m3", "joining", { listed: false }),
      ],
    });
    const studio = all.filter((s) => s.where === "Machines › studio" && limit(s));
    expect(studio.map((s) => [s.label, s.value, s.href])).toEqual([
      ["Max sessions", "6", "/settings/machines/m1#max_sessions"],
      ["Max load per core", "2.5", "/settings/machines/m1#max_load_per_core"],
      ["Min free disk (GB)", "20", "/settings/machines/m1#min_free_disk_gb"],
    ]);
    expect(named(all, "Max sessions", "Machines › mini")?.value).toBe("No limit");
    expect(all.some((s) => s.where === "Machines › joining")).toBe(false);
  });

  it("shows No limit for a limit stored at its no-limit value beside one that is set", () => {
    const all = settingsToFind({
      ...base,
      machines: [
        machine("m1", "studio", { limits: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } }),
        machine("m2", "mini", { limits: { max_sessions: NO_MAX_SESSIONS, max_load_per_core: 2, min_free_disk: 0 } }),
      ],
    });
    const values = (where: string) => all.filter((s) => s.where === where && limit(s)).map((s) => [s.label, s.value]);
    expect(values("Machines › studio")).toEqual([
      ["Max sessions", "0"],
      ["Max load per core", "No limit"],
      ["Min free disk (GB)", "No limit"],
    ]);
    expect(values("Machines › mini")).toEqual([
      ["Max sessions", "No limit"],
      ["Max load per core", "2"],
      ["Min free disk (GB)", "No limit"],
    ]);
  });

  it("lists the Vims fields with the fleet's Vims settings", () => {
    const all = settingsToFind({ ...base, host: { vims: { kind: "vims", login: "example-vims-bot", vcpu_limit: 12, relay: true } } });
    expect(all.filter((s) => s.where === "Vims").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Login", "example-vims-bot", "/settings/integrations/vims#login"],
      ["vCPU limit", "12", "/settings/integrations/vims#vcpu_limit"],
      ["Relay", "on", "/settings/integrations/vims#relay"],
    ]);
  });

  it("lists this browser's notifications and theme as they are here", () => {
    const all = settingsToFind(base);
    expect(all.filter((s) => s.where === "This browser").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Cards in the page", "On", "/settings/browser#cards"],
      ["Desktop alerts", "On", "/settings/browser#desktop"],
      ["Catch-up when you come back", "Off", "/settings/browser#away"],
      ["Theme", "Dark", "/settings/browser#theme"],
    ]);
    expect(named(settingsToFind({ ...base, desktop: "blocked" }), "Desktop alerts")?.value).toBe("Blocked");
    expect(named(settingsToFind({ ...base, desktop: "ask" }), "Desktop alerts")?.value).toBe("Off");
    expect(named(settingsToFind({ ...base, desktop: "unsupported" }), "Desktop alerts")?.value).toBe("Not supported");
    expect(named(settingsToFind({ ...base, desktop: "allowed", notify: { ...base.notify, desktop: false } }), "Desktop alerts")?.value).toBe("Off");
    expect(named(all, "Theme")).toMatchObject({ where: "This browser", value: "Dark", href: "/settings/browser#theme" });
    expect(named(settingsToFind({ ...base, theme: "light" }), "Theme")?.value).toBe("Light");
    expect(named(settingsToFind({ ...base, theme: "system" }), "Theme")?.value).toBe("System");
  });

  it("lists the fleet's limits under All machines, each opening its field on the list page", () => {
    const fleetLimits = { max_sessions: 6, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 50_000_000_000 };
    const listed = (all: Setting[]) => all.filter((s) => s.where === "Machines › All machines").map((s) => [s.label, s.value, s.href]);
    expect(listed(settingsToFind({ ...base, fleetLimits }))).toEqual([
      ["Max sessions", "6", "/settings/machines#max_sessions"],
      ["Max load per core", "No limit", "/settings/machines#max_load_per_core"],
      ["Min free disk (GB)", "50", "/settings/machines#min_free_disk_gb"],
    ]);
    expect(listed(settingsToFind(base)).map((s) => s[1])).toEqual(["No limit", "No limit", "No limit"]);
  });

  it("makes each one findable by its page, its help and its value, and opens each in its own place", () => {
    const all = settingsToFind({ ...base, factory, machines: [machine("m1", "studio"), machine("m2", "mini")] });
    expect(new Set(all.map((s) => s.href)).size).toBe(all.length);
    expect(named(all, "Model")?.words).toContain("sonnet");
    expect(named(all, "Max sessions", "Machines › mini")?.words).toContain("pauses the machine");
    expect(named(all, "Theme")?.words).toContain("light");
    expect(named(all, "Theme")?.words).toContain("system");
  });
});

describe("spotOn", () => {
  it("reads a field of that page, with or without the leading #, as a shared spot", () => {
    expect(spotOn("factory")("#poll_seconds")).toEqual({ mark: "poll_seconds", kept: false });
    expect(spotOn("browser")("desktop")).toEqual({ mark: "desktop", kept: false });
    expect(spotOn("vims")("relay")).toEqual({ mark: "relay", kept: false });
  });

  it("reads nothing from another page's field, an unknown name or no hash", () => {
    expect(spotOn("factory")("relay")).toBeUndefined();
    expect(spotOn("browser")("poll_seconds")).toBeUndefined();
    expect(spotOn("factory")("")).toBeUndefined();
  });
});

describe("jump palette entry for Account access", () => {
  it("opens the page that holds Grok, Antigravity and each account's switch, found by any of those words", () => {
    const found = named(settingsToFind(base), "Account access");
    expect([found?.where, found?.href]).toEqual(["Settings › AI accounts", "/settings/accounts/access"]);
    for (const word of ["grok", "antigravity", "disable", "sign in"]) expect(JSON.stringify(found).toLowerCase()).toContain(word);
  });
});

describe("jump palette entries for the Director, AI accounts and machine pause", () => {
  const director: DirectorSettings = { paused: true, needs_info: "draft", stuck_retry: "send", disputed_finding: "rule", answers_per_issue: 3, compact_at: 90000, days_kept: 11 };

  it("lists Run the Director, each mode and each limit with the values it holds, each opening its row on Settings → Director", () => {
    const all = settingsToFind({ ...base, director });
    expect(all.filter((s) => s.where === "Director").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Run the Director", "Paused", "/settings/director#paused"],
      ["Run needs info", "Draft", "/settings/director#needs_info"],
      ["Stuck on a fault that is not the run's", "Send", "/settings/director#stuck_retry"],
      ["Disputed finding", "Rule", "/settings/director#disputed_finding"],
      ["Answers per issue", "3", "/settings/director#answers_per_issue"],
      ["Compact at", "90000", "/settings/director#compact_at"],
      ["Days kept", "11", "/settings/director#days_kept"],
    ]);
    expect(named(all, "Run the Director")?.help).toBe("While it is off, drafts stay, nothing is sent, and no ruling is asked.");
    expect(named(all, "Disputed finding")?.help).toContain("the Director rules on it with no person");
  });

  it("shows the Director's defaults when the fleet holds no Director settings", () => {
    const all = settingsToFind(base);
    expect(all.filter((s) => s.where === "Director").map((s) => s.value)).toEqual(["Running", "Off", "Off", "Off", "1", "150000", "7"]);
  });

  it("shows Disputed finding as Off for Director settings written before it existed", () => {
    const older: DirectorSettings = { paused: false, needs_info: "draft", stuck_retry: "send", answers_per_issue: 2 };
    expect(named(settingsToFind({ ...base, director: older }), "Disputed finding")?.value).toBe("Off");
  });

  it("says of no setting that it has no effect yet", () => {
    expect(settingsToFind({ ...base, director }).filter((s) => /no effect/.test(s.help))).toEqual([]);
  });

  it("lands on Compact at and Days kept, and finds each by its help and its page but not as a mode", () => {
    const all = settingsToFind({ ...base, director });
    for (const [label, key, help] of [
      ["Compact at", "compact_at", "The Director's conversation is built again from its records when it reaches this many tokens."],
      ["Days kept", "days_kept", "Events older than this are summarised by a hand-off, then discarded."],
    ]) {
      const entry = named(all, label);
      expect(entry?.href).toBe(`/settings/director#${key}`);
      expect(spotOn("director")(`#${key}`)).toEqual({ mark: key, kept: false });
      expect(entry?.help).toBe(help);
      expect(entry?.words).toContain("Director");
      expect(entry?.words).toContain(help);
      expect(entry?.words).not.toContain("mode");
    }
  });

  it("shows Compact at and Days kept at their defaults for Director settings written before they existed", () => {
    const older: DirectorSettings = { paused: false, needs_info: "draft", stuck_retry: "send", answers_per_issue: 2 };
    const all = settingsToFind({ ...base, director: older });
    expect(named(all, "Compact at")?.value).toBe("150000");
    expect(named(all, "Days kept")?.value).toBe("7");
  });

  it("lists AI accounts' default model and effort, each opening its row on Settings → AI accounts", () => {
    const all = settingsToFind({ ...base, accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } });
    expect(all.filter((s) => s.where === "AI accounts").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Model", "sonnet", "/settings/accounts#model"],
      ["Effort", "medium", "/settings/accounts#effort"],
    ]);
    expect(named(all, "Model", "AI accounts")?.help).toBe("The model a new session starts with.");
    expect(settingsToFind(base).filter((s) => s.where === "AI accounts").map((s) => s.value)).toEqual(["opus", "high"]);
  });

  it("gives AI accounts' Effort the unknown-effort help when the fleet holds an effort Claude Code does not know", () => {
    const all = settingsToFind({ ...base, accounts: { defaults: { provider: "claude", model: "sonnet", effort: "extreme" } } });
    const effort = named(all, "Effort", "AI accounts");
    expect(effort?.value).toBe("extreme");
    expect(effort?.help).toBe("Not a known effort, so a new session starts at high.");
    expect(named(settingsToFind({ ...base, accounts: { defaults: { provider: "claude", model: "sonnet", effort: "low" } } }), "Effort", "AI accounts")?.help).toBe("The effort a new session starts with.");
  });

  it("lists each listed machine's Take new work first on that machine's page, as Paused or Taking work", () => {
    const all = settingsToFind({ ...base, machines: [machine("m1", "studio", { paused: true }), machine("m2", "mini"), machine("m3", "joining", { listed: false })] });
    expect(all.filter((s) => s.label === "Take new work").map((s) => [s.where, s.value, s.href])).toEqual([
      ["Machines › studio", "Paused", "/settings/machines/m1#pause"],
      ["Machines › mini", "Taking work", "/settings/machines/m2#pause"],
    ]);
    expect(all.filter((s) => s.where === "Machines › studio")[0].label).toBe("Take new work");
    expect(named(all, "Take new work", "Machines › mini")?.help).toContain("A paused mini takes no new factory run");
  });

  it("finds each new entry by its page and its kind of setting", () => {
    const all = settingsToFind({ ...base, factory, director, machines: [machine("m1", "studio")] });
    expect(new Set(all.map((s) => s.href)).size).toBe(all.length);
    expect(named(all, "Disputed finding")?.words).toContain("Director");
    expect(named(all, "Run needs info")?.words).toContain("mode");
    expect(named(all, "Effort", "AI accounts")?.words).toContain("default");
    expect(named(all, "Take new work")?.words).toContain("paused");
  });

  it("reads each new field as a spot on its own page only", () => {
    expect(spotOn("director")("#disputed_finding")).toEqual({ mark: "disputed_finding", kept: false });
    expect(spotOn("director")("paused")).toEqual({ mark: "paused", kept: false });
    expect(spotOn("accounts")("#effort")).toEqual({ mark: "effort", kept: false });
    expect(spotOn("machine")("#pause")).toEqual({ mark: "pause", kept: false });
    expect(spotOn("director")("model")).toBeUndefined();
    expect(spotOn("accounts")("paused")).toBeUndefined();
  });
});

describe("useSettingsToFind theme choice", () => {
  afterEach(() => {
    cleanup();
    setTheme("system");
    localStorage.clear();
  });

  const found = () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const { notify, desktop } = base;
    const machines: MachineView[] = [];
    return renderHook(() => useSettingsToFind({ machines, notify, desktop }), { wrapper });
  };

  it("shows the theme this browser chose, System included, and follows a new choice", () => {
    localStorage.setItem("foundry.theme", "system");
    const { result } = found();
    expect(named(result.current, "Theme")?.value).toBe("System");
    act(() => setTheme("light"));
    expect(named(result.current, "Theme")?.value).toBe("Light");
    act(() => setTheme("system"));
    expect(named(result.current, "Theme")?.value).toBe("System");
  });
});

describe("council", () => {
  const council: CouncilSettings = { correctness: { model: "opus", effort: "max" }, intent: { effort: "low" } };

  it("lists each seat's model and effort with the value the seat holds, or Factory's, each opening its row on the Council Review Gate page", () => {
    const all = settingsToFind({ ...base, council });
    expect(all.filter((s) => s.where === "Council Review Gate").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Correctness agent", "Claude", "/settings/council-gate#correctness_agent"],
      ["Correctness model", "opus", "/settings/council-gate#correctness_model"],
      ["Correctness effort", "max", "/settings/council-gate#correctness_effort"],
      ["Shipping risk agent", "Claude", "/settings/council-gate#shipping_risk_agent"],
      ["Shipping risk model", "Factory's", "/settings/council-gate#shipping_risk_model"],
      ["Shipping risk effort", "Factory's", "/settings/council-gate#shipping_risk_effort"],
      ["Intent agent", "Claude", "/settings/council-gate#intent_agent"],
      ["Intent model", "Factory's", "/settings/council-gate#intent_model"],
      ["Intent effort", "low", "/settings/council-gate#intent_effort"],
    ]);
    expect(named(all, "Shipping risk effort")?.help).toBe("What breaks if it’s wrong, and how hard is it to undo?");
  });

  it("reads every seat as Factory's when the fleet holds no council settings", () => {
    expect(settingsToFind(base).filter((s) => s.where === "Council Review Gate").map((s) => s.value)).toEqual(["Claude", "Factory's", "Factory's", "Claude", "Factory's", "Factory's", "Claude", "Factory's", "Factory's"]);
  });

  it("finds each entry by its page", () => {
    const all = settingsToFind({ ...base, council });
    expect(new Set(all.map((s) => s.href)).size).toBe(all.length);
    expect(named(all, "Intent model")?.words).toContain("Council");
  });

  it("reads each council field as a spot on the Council Review Gate page only, so a landing on #intent_model finds its row", () => {
    expect(spotOn("council-gate")("#intent_model")).toEqual({ mark: "intent_model", kept: false });
    expect(spotOn("council-gate")("shipping_risk_effort")).toEqual({ mark: "shipping_risk_effort", kept: false });
    expect(spotOn("council-gate")("model")).toBeUndefined();
    expect(spotOn("director")("intent_model")).toBeUndefined();
  });

  it("hands the council settings through useSettingsToFind", () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const { result } = renderHook(() => useSettingsToFind({ machines: [], council, notify: base.notify, desktop: base.desktop }), { wrapper });
    expect(named(result.current, "Correctness model")?.value).toBe("opus");
  });
});

describe("Codex in the settings search", () => {
  const codex = { model: "gpt-5.6-sol", effort: "high" };
  const council: CouncilSettings = { correctness: { model: "opus", codex } };
  const listed = (where: string, input: Partial<Parameters<typeof settingsToFind>[0]> = {}) =>
    settingsToFind({ ...base, ...input })
      .filter((s) => s.where === where)
      .map((s) => [s.label, s.value, s.href.split("#")[1]]);

  it("says in the Model and Effort help what a build starts with while the settings hold codex", () => {
    const all = settingsToFind({ ...base, factory: { ...factory, codex } });
    expect(named(all, "Model", "Factory")?.help).toContain("Builds run on Codex, with the model and effort set for it.");
    expect(named(all, "Effort", "Factory")?.help).toBe("The effort review and gate sessions start with. A build starts with the Codex effort.");
    expect(named(settingsToFind({ ...base, factory }), "Effort", "Factory")?.help).toBe("The effort a run's session starts with.");
  });

  describe("while open", () => {
    it("lists the build agent, and the Codex model and effort only while builds are on Codex", () => {
      expect(listed("Factory", { factory }).slice(7)).toEqual([
        ["Check PRs for feedback every", "15 min", "feedback_seconds"],
        ["Build agent", "Claude", "agent"],
      ]);
      expect(listed("Factory", { factory: { ...factory, codex } }).slice(8)).toEqual([
        ["Build agent", "Codex", "agent"],
        ["Codex model", "gpt-5.6-sol", "codex_model"],
        ["Codex effort", "high", "codex_effort"],
      ]);
    });

    it("lists each seat's agent, with the model and effort of the agent it is on", () => {
      expect(listed("Council Review Gate", { council }).slice(0, 6)).toEqual([
        ["Correctness agent", "Codex", "correctness_agent"],
        ["Correctness Codex model", "gpt-5.6-sol", "correctness_codex_model"],
        ["Correctness Codex effort", "high", "correctness_codex_effort"],
        ["Shipping risk agent", "Claude", "shipping_risk_agent"],
        ["Shipping risk model", "Factory's", "shipping_risk_model"],
        ["Shipping risk effort", "Factory's", "shipping_risk_effort"],
      ]);
    });

    it("reads each as a spot on its own page", () => {
      for (const key of ["agent", "codex_model", "codex_effort"]) expect(spotOn("factory")(key)).toEqual({ mark: key, kept: false });
      for (const key of ["intent_agent", "intent_codex_model", "intent_codex_effort", "intent_model"]) expect(spotOn("council-gate")(key)).toEqual({ mark: key, kept: false });
    });
  });
});

describe("council agents in the settings search", () => {
  const council: CouncilSettings = {
    correctness: { model: "opus", agent: { provider: "grok", model: "grok-4.5", effort: "high" } },
    shipping_risk: { agent: { provider: "antigravity", model: "gemini-3.6-flash-high" } },
  };
  const listed = () =>
    settingsToFind({ ...base, council })
      .filter((s) => s.where === "Council Review Gate")
      .map((s) => [s.label, s.value]);
  const claude = (seat: string, model = "Factory's") => [
    [`${seat} model`, model],
    [`${seat} effort`, "Factory's"],
  ];

  it("lists each seat's agent with the fields that agent takes while both are open", () => {
    seatsOn.antigravity = true;
    expect(listed()).toEqual([
      ["Correctness agent", "Grok"],
      ["Correctness Grok model", "grok-4.5"],
      ["Correctness Grok effort", "high"],
      ["Shipping risk agent", "Antigravity"],
      ["Shipping risk Antigravity model", "gemini-3.6-flash-high"],
      ["Intent agent", "Claude"],
      ...claude("Intent"),
    ]);
  });

  it("reads a spot only for a field of an open agent", () => {
    for (const key of ["intent_agent", "intent_grok_model", "intent_grok_effort", "intent_codex_model", "intent_codex_effort", "intent_model"]) expect(spotOn("council-gate")(key)).toEqual({ mark: key, kept: false });
    expect(spotOn("council-gate")("intent_antigravity_model")).toBeUndefined();
  });
});

describe("a council list in the settings search", () => {
  const council: CouncilSettings = { seats: [{ lens: "correctness", model: "opus" }, { lens: "intent" }, { lens: "correctness", effort: "max" }] };

  it("lists each seat's fields under its own name, each opening its own row", () => {
    const all = settingsToFind({ ...base, council });
    expect(all.filter((s) => s.where === "Council Review Gate").map((s) => [s.label, s.value, s.href.split("#")[1]])).toEqual([
      ["Correctness 1 agent", "Claude", "seats_0_agent"],
      ["Correctness 1 model", "opus", "seats_0_model"],
      ["Correctness 1 effort", "Factory's", "seats_0_effort"],
      ["Intent agent", "Claude", "seats_1_agent"],
      ["Intent model", "Factory's", "seats_1_model"],
      ["Intent effort", "Factory's", "seats_1_effort"],
      ["Correctness 2 agent", "Claude", "seats_2_agent"],
      ["Correctness 2 model", "Factory's", "seats_2_model"],
      ["Correctness 2 effort", "max", "seats_2_effort"],
    ]);
  });

  it("lists a seat whose lens this build does not know, and every seat after it", () => {
    const all = settingsToFind({ ...base, council: { seats: [{ lens: "unknown", model: "opus" }, { lens: "intent" }] } });
    expect(all.filter((s) => s.where === "Council Review Gate").map((s) => s.label)).toEqual(["Unknown lens agent", "Unknown lens model", "Unknown lens effort", "Intent agent", "Intent model", "Intent effort"]);
  });

  it("names a seat on an added lens by that lens, with its question", () => {
    const lens = { id: "8c1f-4a", name: "Accessibility", question: "Can someone use it with a keyboard?" } as const;
    const all = settingsToFind({ ...base, council: { lenses: [lens], seats: [{ lens: "intent" }, { lens: lens.id }, { lens: lens.id }] } });
    expect(all.filter((s) => s.where === "Council Review Gate").map((s) => s.label)).toEqual(["Intent", "Accessibility 1", "Accessibility 2"].flatMap((seat) => ["agent", "model", "effort"].map((part) => `${seat} ${part}`)));
    expect(named(all, "Accessibility 1 model")?.help).toBe(lens.question);
  });

  it("reads a seat's place in the list as a spot, only for a field of an open agent", () => {
    expect(spotOn("council-gate")("#seats_11_model")).toEqual({ mark: "seats_11_model", kept: false });
    for (const key of ["seats_model", "seats_1_", "seats_x_model", "seats_1_antigravity_model"]) expect(spotOn("council-gate")(key)).toBeUndefined();
    for (const key of ["seats_1_codex_model", "seats_1_agent"]) expect(spotOn("council-gate")(key)).toEqual({ mark: key, kept: false });
  });
});

describe("the experiments in the settings search", () => {
  afterEach(() => {
    localStorage.clear();
    forgetExperiments();
  });

  it("finds What this unlocks on Settings → Labs, off until it is on", () => {
    const found = (experiments?: string[]) => named(settingsToFind({ ...base, experiments }), "What this unlocks", "Labs");
    expect(found()).toMatchObject({ value: "Off", href: "/settings/labs#unlocks" });
    expect(found(["unlocks"])?.value).toBe("On");
  });

  it("finds Click away to close on Settings → Labs, off until it is on", () => {
    const found = (experiments?: string[]) => named(settingsToFind({ ...base, experiments }), "Click away to close", "Labs");
    expect(found()).toMatchObject({ value: "Off", href: "/settings/labs#clickAway" });
    expect(found(["unlocks"])?.value).toBe("Off");
    expect(found(["clickAway"])?.value).toBe("On");
  });

  it("follows the switch through useSettingsToFind", () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const { result } = renderHook(() => useSettingsToFind({ machines: [], notify: base.notify, desktop: base.desktop }), { wrapper });
    expect(named(result.current, "What this unlocks")?.value).toBe("Off");
    act(() => setExperiment("unlocks", true));
    expect(named(result.current, "What this unlocks")?.value).toBe("On");
  });

  it("marks the experiment's place on the page and nothing else", () => {
    expect(spotOn("labs")("#unlocks")).toEqual({ mark: "unlocks", kept: false });
    expect(spotOn("labs")("#clickAway")).toEqual({ mark: "clickAway", kept: false });
    expect(spotOn("labs")("#other")).toBeUndefined();
  });
});

describe("detailed sessions in the settings search", () => {
  const found = (detailedSessions?: boolean) => named(settingsToFind({ ...base, detailedSessions }), "Detailed sessions", "Labs");

  it("finds Detailed sessions on Settings → Labs with the fleet's value", () => {
    expect(found()).toMatchObject({ value: "Off", href: "/settings/labs#detailed-sessions" });
    expect(found(false)?.value).toBe("Off");
    expect(found(true)?.value).toBe("On");
  });

  it("follows the fleet's value through useSettingsToFind", () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const { result, rerender } = renderHook(({ on }: { on: boolean }) => useSettingsToFind({ machines: [], notify: base.notify, desktop: base.desktop, detailedSessions: on }), { wrapper, initialProps: { on: false } });
    expect(named(result.current, "Detailed sessions")?.value).toBe("Off");
    rerender({ on: true });
    expect(named(result.current, "Detailed sessions")?.value).toBe("On");
  });

  it("marks its place on the page", () => {
    expect(spotOn("labs")("#detailed-sessions")).toEqual({ mark: "detailed-sessions", kept: false });
  });
});
