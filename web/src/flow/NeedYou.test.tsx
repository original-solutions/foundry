import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { type ReactNode, useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HeldUp, Project, SessionState } from "../api";
import type { AttentionItem } from "../attention/attention";
import { emptyState, SETTLED_FOR, type MachineView, type SessionView, type SettledSession, type WorkspaceView } from "../fleet";
import type { FleetViewValue } from "../FleetView";
import { Shell, type ShellValue } from "../pages";
import { useResume } from "../resume";
import { TerminalActions } from "../TerminalMenu";
import { letters } from "../face";
import { heldUp, ME, settings, waitingIssue } from "../test-fixtures";
import { fakeDaemon, json, renderApp, withBoard, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { kindWord, needOf } from "./needText";
import { FlowRoute } from "./FlowPage";
import { FlowTopBar, useFlowNeeds } from "./FlowTopBar";
import { ATTENTION_EVERY, flowAttentionKey } from "./attention";
import { useFlowBoard } from "./useFlowBoard";
import type { FlowCard as Placed, FlowTerminal, FlowWorkspace } from "./place";

function Bar() {
  return <FlowTopBar needs={useFlowNeeds(useFlowBoard())} />;
}

const NOW = 1_800_000_000_000;

const projects: Project[] = [{ id: "p0", name: "foundry", repo: "https://github.com/o/r" }];

const noShell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

const sessionView = (extra: Partial<SessionView> = {}): SessionView => ({ id: "s1", model: "opus", name: "claude", state: "waiting_for_you", terminal: "t1", ...extra });

const view = (extra: Partial<WorkspaceView> = {}): WorkspaceView => ({ id: "w1", name: "login-fix", branch: "login-fix", base: "main", project: "foundry", projectId: "p0", sessions: [], shells: [], ...extra });

const machineWith = (workspaces: WorkspaceView[], extra: Partial<MachineView> = {}): MachineView => ({ id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces, ...extra });

const item = (kind: string, extra: Partial<AttentionItem> = {}): AttentionItem => ({
  id: "i1",
  kind,
  project: null,
  machine: ME,
  machine_name: "foundry-studio",
  what: "Something happened: the detail of it",
  todo: "do it",
  terminal: null,
  issue_url: null,
  pr_url: null,
  retryable: false,
  ...extra,
});

const row = (state: SessionState, extra: Partial<Extract<FlowTerminal, { kind: "session" }>> = {}): FlowTerminal => ({ kind: "session", terminal: "t1", session: "s1", state, model: "opus", workspace: "w1", ...extra });

const placed = (extra: Partial<Placed> = {}): Placed => ({
  key: "k",
  kind: "manual",
  column: "need",
  project: "p0",
  title: "login-fix",
  workspaces: [],
  terminals: [],
  items: [],
  feedbackWaiting: false,
  dead: false,
  waitsForGateSlot: false,
  blocked: false,
  ...extra,
});

function sessionCard(state: SessionState, items: AttentionItem[], said?: string): Placed {
  const workspace = view({ sessions: [sessionView({ state, ...(said !== undefined && { said }) })] });
  const machine = machineWith([workspace]);
  const terminal = row(state, { machine });
  return placed({ key: "w1", workspaces: [{ workspace, machine }], terminals: [terminal], lead: terminal, items });
}

function fleetWorkspace(): FlowWorkspace {
  const workspace = view({ id: "w9", name: "fac-42-1" });
  return { workspace, machine: machineWith([workspace]) };
}

function heldCard(held: HeldUp, items: AttentionItem[], workspaces: FlowWorkspace[] = [fleetWorkspace()]): Placed {
  return placed({ key: held.run, kind: "run", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Fix login", run: { item: held, held: held.kind }, workspaces, items });
}

const alertCard = (one: AttentionItem): Placed => placed({ key: one.id, kind: "alert", project: one.project ?? undefined, title: one.what, items: [one], reasons: [one.id] });

const confirmDismiss = (card: HTMLElement) => {
  fireEvent.click(within(card).getByRole("button", { name: "Dismiss" }));
  fireEvent.click(within(screen.getByRole("dialog", { name: "Dismiss this permanently?" })).getByRole("button", { name: "Dismiss" }));
};

async function showCard(card: Placed, shell: Partial<ShellValue> = {}) {
  await renderApp(
    <Shell.Provider value={{ ...noShell, ...shell }}>
      <FlowCard card={card} now={NOW} projects={projects} machines={[]} typical={undefined} />
    </Shell.Provider>,
    "/",
  );
  return screen.getByRole("article");
}

const reasonOf = (card: HTMLElement) => card.querySelector("[data-reason]") as HTMLElement | null;
const actionsOf = (card: HTMLElement) => [...card.querySelectorAll("[data-actions] > *")].map((e) => e.textContent);
const primary = (e: HTMLElement) => e.className.includes("bg-(--flow-accent)") && e.className.includes("text-(--flow-on-accent)");
const secondary = (e: HTMLElement) => e.className.includes("bg-(--flow-raised)") && !e.className.includes("bg-(--flow-accent)");
const hrefOf = (card: HTMLElement, name: string) => within(card).getByRole("link", { name }).getAttribute("href");

function expectReason(card: HTMLElement, text: string, tone: "warn" | "err") {
  const reason = reasonOf(card);
  expect(reason?.textContent).toBe(text);
  expect(reason?.className).toContain(`text-(--flow-${tone})`);
}

const runOf = (card: HTMLElement) => card.querySelector("[data-run-message]") as HTMLElement | null;

function expectRun(card: HTMLElement, text: string, kind: "stuck" | "needs_info") {
  expect(reasonOf(card)).toBeNull();
  const box = runOf(card);
  expect(box?.getAttribute("data-run-message")).toBe(kind);
  expect(box?.firstElementChild?.textContent).toBe(kind === "stuck" ? "RUN · STUCK" : "RUN · NEEDS INFO");
  expect(box?.firstElementChild?.className).toContain(kind === "stuck" ? "text-(--flow-err)" : "text-(--flow-warn)");
  const said = box?.querySelector("[data-run-text]");
  expect(said?.textContent).toBe(text.charAt(0).toUpperCase() + text.slice(1));
  expect(said?.className).toContain("text-(--flow-text)");
}

afterEach(() => vi.unstubAllGlobals());

describe("need you table rows", () => {
  it("session_waiting: the session's question in warn, with Open", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("waiting_for_you", [item("session_waiting", { terminal: "t1", what: "login-fix is waiting for you" })], "Which base branch?\n\nI found two."));
    expect(within(card).getByRole("heading", { name: "login-fix" })).toBeDefined();
    expectReason(card, "Which base branch?", "warn");
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(primary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("session_waiting: what Claude Code asks, when the session is in the middle of a turn and has said nothing", async () => {
    fakeDaemon({});
    const asks = sessionCard("waiting_for_you", [item("session_waiting", { terminal: "t1", what: "login-fix is waiting for you" })]);
    asks.workspaces[0].workspace.sessions[0].now = { kind: "ask", text: "Claude needs your permission to use Bash" };
    expectReason(await showCard(asks), "Claude needs your permission to use Bash", "warn");
    cleanup();
    asks.workspaces[0].workspace.sessions[0].now = { kind: "tool", text: "$ npm test" };
    expectReason(await showCard(asks), "login-fix is waiting for you", "warn");
  });

  it("session_waiting: the item's what when the session said nothing", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("waiting_for_you", [item("session_waiting", { terminal: "t1", what: "login-fix is waiting for you" })]));
    expectReason(card, "login-fix is waiting for you", "warn");
  });

  it.each(["session_stuck", "session_failed"])("%s: the item detail in err, with Open and no Close terminal", async (kind) => {
    fakeDaemon({});
    const card = await showCard(sessionCard("stuck", [item(kind, { terminal: "t1", what: "Session stuck: no output for 20 minutes" })]));
    expectReason(card, "no output for 20 minutes", "err");
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("scheduled_over_limit: the item detail in warn, with Open, as session_waiting has", async () => {
    fakeDaemon({});
    const what = "Scheduled session over its limit: still running past 120 minutes";
    const card = await showCard(sessionCard("working", [item("scheduled_over_limit", { terminal: "t1", what, title: "Scheduled session over its limit", detail: "still running past 120 minutes" })]));
    expectReason(card, "still running past 120 minutes", "warn");
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("run_stuck: the held run's reason in a RUN · STUCK block, with Retry primary and Changes secondary when retryable", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", reason: "gate red three times" }), [item("run_stuck", { retryable: true, issue_url: "https://github.com/o/r/issues/42", what: "Run stuck: o/r#42" })]));
    expect(within(card).getByRole("heading", { name: "Fix login" })).toBeDefined();
    expectRun(card, "gate red three times", "stuck");
    expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Retry" }))).toBe(true);
    expect(secondary(within(card).getByRole("button", { name: "Changes" }))).toBe(true);
  });

  it("run_stuck: no Retry when the item is not retryable", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", reason: "gate red three times" }), [item("run_stuck", { retryable: false })]));
    expect(actionsOf(card)).toEqual(["Changes"]);
  });

  it("run_needs_info: the held run's reason in a RUN · NEEDS INFO block, with Changes primary", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "which login page?" }), [item("run_needs_info")]));
    expectRun(card, "which login page?", "needs_info");
    expect(actionsOf(card)).toEqual(["Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Changes" }))).toBe(true);
  });

  it("setup_failed: the item detail in err, with Open and Close terminal when closable", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("failed", [item("setup_failed", { terminal: "t1", what: "Setup failed: npm ci exited 1" })]));
    expectReason(card, "npm ci exited 1", "err");
    expect(actionsOf(card)).toEqual(["Open", "Close terminal"]);
    expect(secondary(within(card).getByRole("button", { name: "Close terminal" }))).toBe(true);
  });

  it("setup_failed: no Close terminal when the item has no terminal, and Open goes to the lead", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("failed", [item("setup_failed", { terminal: null, what: "Setup failed: npm ci exited 1" })]));
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("keyboard_held: the item detail in warn, with Open", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("working", [item("keyboard_held", { terminal: "t1", what: "You hold the keyboard: in login-fix" })]));
    expectReason(card, "in login-fix", "warn");
    expect(actionsOf(card)).toEqual(["Open"]);
  });

  it("app_lacks_actions: the App and the repo in warn on the project's card, with no button", async () => {
    fakeDaemon({});
    const title = "GitHub App cannot stop CI runs";
    const detail = "original-solutions-foundry may not write to Actions on original-solutions/foundry";
    const one = item("app_lacks_actions", { project: "p0", title, detail, what: `${title}: ${detail}` });
    const card = await showCard(alertCard(one));
    expect(within(card).getByRole("heading", { name: title })).toBeDefined();
    expectReason(card, detail, "warn");
    expect(kindWord(one)).toBe("project");
    expect(actionsOf(card)).toEqual([]);
  });

  it("director_token_missing: the machine with no token in warn, with Open Settings to Settings · Machines", async () => {
    fakeDaemon({});
    const one = item("director_token_missing", { project: "p0", title: "Director's token is missing", detail: "Waiting: the Director's token is not set on studio", what: "Director's token is missing: Waiting: the Director's token is not set on studio" });
    const card = await showCard(alertCard(one));
    expect(within(card).getByRole("heading", { name: "Director's token is missing" })).toBeDefined();
    expectReason(card, "Waiting: the Director's token is not set on studio", "warn");
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(primary(within(card).getByRole("link", { name: "Open Settings" }))).toBe(true);
    expect(hrefOf(card, "Open Settings")).toBe("/settings/machines");
  });

  it("director_token_missing on its run's card says the wait and offers Open Settings to Settings · Machines", async () => {
    fakeDaemon({});
    const one = item("director_token_missing", { project: "p0", title: "Director's token is missing", detail: "Waiting: the Director's token is not set on studio", what: "Director's token is missing: Waiting: the Director's token is not set on studio" });
    const card = await showCard(placed({ key: "o__r__42__1", kind: "run", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Fix login", items: [one] }));
    expectReason(card, "Waiting: the Director's token is not set on studio", "warn");
    expect(hrefOf(card, "Open Settings")).toBe("/settings/machines");
  });

  it.each(["factory_idle", "foreign_claim"])("%s: a project alert in err, with Open Settings to Settings · Factory", async (kind) => {
    fakeDaemon({});
    const card = await showCard(alertCard(item(kind, { project: "p0", what: "foundry factory is idle: tc-review-gate issue #42 returns 404 on every pass" })));
    expect(within(card).getByRole("heading", { name: "foundry factory is idle" })).toBeDefined();
    expectReason(card, "tc-review-gate issue #42 returns 404 on every pass", "err");
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(primary(within(card).getByRole("link", { name: "Open Settings" }))).toBe(true);
    expect(hrefOf(card, "Open Settings")).toBe("/settings/factory#project:p0");
  });

  it.each([
    ["machine_offline", "err"],
    ["disk_low", "warn"],
    ["update_refused", "warn"],
    ["webhook_failing", "warn"],
    ["gateway_unhealthy", "err"],
    ["gateway_refuses_keys", "err"],
    ["static_key_in_use", "err"],
  ] as const)("%s: a machine alert in %s, with Open Settings to that machine", async (kind, tone) => {
    fakeDaemon({});
    const card = await showCard(alertCard(item(kind, { what: "foundry-studio: it went wrong" })));
    expect(within(card).getByRole("heading", { name: "foundry-studio" })).toBeDefined();
    expectReason(card, "it went wrong", tone);
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(hrefOf(card, "Open Settings")).toBe(`/settings/machines/${ME}`);
  });

  it("claude_logged_out: a machine alert in err, with Open Settings to AI accounts, where Claude is signed in", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("claude_logged_out", { what: "foundry-studio: it went wrong" })));
    expectReason(card, "it went wrong", "err");
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(hrefOf(card, "Open Settings")).toBe("/settings/accounts");
  });

  it("placement_waiting: a fleet alert in warn, with Open Machines", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("placement_waiting", { what: "Placement waiting: no machine has room" })));
    expectReason(card, "no machine has room", "warn");
    expect(actionsOf(card)).toEqual(["Open Machines"]);
    expect(primary(within(card).getByRole("link", { name: "Open Machines" }))).toBe(true);
    expect(hrefOf(card, "Open Machines")).toBe("/machines");
  });

  it("setting_overwritten: a fleet alert in warn, with Open Settings", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("setting_overwritten", { what: "Setting overwritten: max runs went from 3 to 2" })));
    expectReason(card, "max runs went from 3 to 2", "warn");
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(hrefOf(card, "Open Settings")).toBe("/settings");
  });
});

describe("cleanup failed", () => {
  it("names the machine and how many folders, and opens that machine's Storage page", async () => {
    fakeDaemon({});
    const title = "Cleanup failed on foundry-studio";
    const detail = "Foundry could not delete 2 folders and keeps trying.";
    const card = await showCard(alertCard(item("cleanup_failed", { what: `${title}: ${detail}`, title, detail })));
    expect(within(card).getByRole("heading", { name: title })).toBeDefined();
    expectReason(card, detail, "warn");
    expect(actionsOf(card)).toEqual(["Open Storage"]);
    expect(hrefOf(card, "Open Storage")).toBe(`/machines/${ME}/storage`);
  });
});

describe("need you item title and detail", () => {
  it("splits what at its first colon and space", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0", what: "foundry factory is idle: a: b" })));
    expect(within(card).getByRole("heading", { name: "foundry factory is idle" })).toBeDefined();
    expect(reasonOf(card)?.textContent).toBe("a: b");
  });

  it("uses the whole what for both when it has no colon and space", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("disk_low", { what: "Disk is low" })));
    expect(within(card).getByRole("heading", { name: "Disk is low" })).toBeDefined();
    expect(reasonOf(card)?.textContent).toBe("Disk is low");
  });

  it("shows an item's title whole, with no reason line, when it has a title and no detail", async () => {
    fakeDaemon({});
    const title = "Issue #77 of foundry, feat: add login, is in factory:building under a claim that is not Foundry's";
    const card = await showCard(alertCard(item("foreign_claim", { project: "p0", what: title, title })));
    expect(within(card).getByRole("heading", { name: title })).toBeDefined();
    expect(reasonOf(card)).toBeNull();
  });

  it("shows an item's title and its detail apart", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0", what: "Issue #5, fix: a, is idle: no word", title: "Issue #5, fix: a, is idle", detail: "no word" })));
    expect(within(card).getByRole("heading", { name: "Issue #5, fix: a, is idle" })).toBeDefined();
    expect(reasonOf(card)?.textContent).toBe("no word");
  });

  it("shows the what of a joined card's item as its reason when the item has a title and no detail", async () => {
    fakeDaemon({});
    const what = "The setup of fac-42-1 on studio failed: exit 1";
    const card = await showCard(sessionCard("failed", [item("setup_failed", { terminal: "t1", what, title: what })]));
    expect(reasonOf(card)?.textContent).toBe(what);
  });

  it("gives no need for an alert whose item has a title and no detail, so its card and its peek have no reason line", () => {
    const title = "Issue #77 of foundry, feat: add login, is in factory:building under a claim that is not Foundry's";
    expect(needOf(alertCard(item("foreign_claim", { project: "p0", what: title, title })))).toBeUndefined();
    expect(needOf(alertCard(item("factory_idle", { project: "p0", what: "a is idle: b", title: "a is idle", detail: "b" })))).toEqual({ reason: "b", tone: "err" });
  });
});

describe("quiet factory status reason", () => {
  it("shows a quiet factory's title as its heading and the holder's status reason as its reason line", async () => {
    fakeDaemon({});
    const title = "The factory of foundry has had no word for 10 minutes from trilogy-mac, which holds its lease at generation 4";
    const detail = "its status says: gh failed three passes running";
    const card = await showCard(alertCard(item("factory_idle", { project: "p0", what: `${title}: ${detail}`, title, detail })));
    expect(within(card).getByRole("heading", { name: title })).toBeDefined();
    expect(reasonOf(card)?.textContent).toBe(detail);
  });
});

describe("need you alert head", () => {
  it("shows the project chip, then project, and no rows", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0" })));
    expect(within(card).queryByText("studio")).toBeNull();
    expect(within(card).getByText("project").className).toContain("text-(--flow-muted)");
    expect(within(card).queryAllByRole("listitem")).toHaveLength(0);
  });

  it("shows the machine's strip label in a raised chip, then machine, when the item names no project", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("machine_offline")));
    const chip = within(card).getByText("studio");
    expect(chip.className).toContain("bg-(--flow-raised)");
    expect(chip.className).toContain("text-(--flow-muted)");
    expect(within(card).getByText("machine").className).toContain("text-(--flow-muted)");
  });

  it("names a fleet item fleet", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("placement_waiting")));
    expect(within(card).getByText("fleet")).toBeDefined();
  });

  const issuePage = "https://github.com/example/tally-sheets/issues/2410";

  it.each([
    ["a run_stuck item that cannot be read", item("run_stuck", { id: "example__tally-sheets__2410__1:unreadable", project: "p0", issue_url: issuePage })],
    ["a run_needs_info item", item("run_needs_info", { project: "p0", issue_url: issuePage })],
    ["an item of an unknown kind", item("factory_from_later", { project: "p0", issue_url: issuePage })],
  ])("links the issue of %s after the chip and the kind word, in a new tab", async (_, one) => {
    fakeDaemon({});
    const card = await showCard(alertCard(one));
    const link = within(card).getByRole("link", { name: "#2410" });
    expect(link.getAttribute("href")).toBe(issuePage);
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noreferrer");
    expect(link.className.split(" ")).toEqual(expect.arrayContaining(["font-flow-mono", "text-[11px]", "text-(--flow-muted)", "hover:underline"]));
    const chip = within(card).getByRole("button", { name: "Filter by foundry" });
    const word = within(card).getByText("project");
    expect(chip.compareDocumentPosition(word) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(word.compareDocumentPosition(link) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(card).queryByRole("button", { name: /link to/ })).toBeNull();
  });

  it("shows no issue link when the item names no issue", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0", issue_url: null })));
    expect(within(card).queryByRole("link", { name: /^#/ })).toBeNull();
  });

  it("shows no issue link when the item's issue_url is not a GitHub issue page", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("run_stuck", { project: "p0", issue_url: "https://gitlab.com/o/r/-/issues/3" })));
    expect(within(card).queryByRole("link", { name: /^#/ })).toBeNull();
  });
});

describe("need you alert chip for machine names that share a first part", () => {
  const chipOf = async (name: string, fleet: string[]) => {
    fakeDaemon({});
    const machines = fleet.map((n, i) => machineWith([], { id: i === 0 ? ME : `m${i}`, name: n }));
    await renderApp(
      <Shell.Provider value={noShell}>
        <FlowCard card={alertCard(item("machine_offline", { machine_name: name }))} now={NOW} projects={projects} machines={machines} typical={undefined} />
      </Shell.Provider>,
      "/",
    );
    return within(screen.getByRole("article")).getByText("machine").previousElementSibling?.textContent;
  };

  it("shows the machine's full name when another machine in the fleet has the same short name", async () => {
    expect(await chipOf("rack-1", ["rack-1", "rack-2", "studio"])).toBe("rack-1");
  });

  it("keeps the short name when no other machine in the fleet shares it", async () => {
    expect(await chipOf("foundry-w1", ["foundry-w1", "foundry-w2", "trilogy-mac"])).toBe("w1");
  });
});

describe("need you cards with no item", () => {
  it.each([
    ["stuck", "Stuck", "err"],
    ["failed", "Failed", "err"],
    ["waiting_for_you", "Waiting for you", "warn"],
  ] as const)("a %s session gives its state as the reason, with Open", async (state, label, tone) => {
    fakeDaemon({});
    const card = await showCard(sessionCard(state, []));
    expectReason(card, label, tone);
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("a waiting session that said something gives its question", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("waiting_for_you", [], "Ship it now?"));
    expectReason(card, "Ship it now?", "warn");
  });

  it.each(["idle", "finished"] as const)("an %s manual card has no reason, and Open to its lead session", async (state) => {
    fakeDaemon({});
    const card = await showCard(sessionCard(state, []));
    expect(reasonOf(card)).toBeNull();
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });
});

describe("need you joined items", () => {
  it("takes the reason and colour from the first of two items", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("stuck", [item("keyboard_held", { id: "a", terminal: "t1", what: "You hold: the keyboard" }), item("session_stuck", { id: "b", terminal: "t1", what: "Stuck: twenty minutes" })]));
    expectReason(card, "the keyboard", "warn");
  });

  it("hides Changes on a card with no workspace on this fleet", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "which?" }), [item("run_needs_info")], []));
    expect(within(card).queryByRole("button", { name: "Changes" })).toBeNull();
  });
});

describe("need you strokes", () => {
  it("draws an err reason's card with the err line", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("stuck", []));
    expect(card.className).toContain("outline-(--flow-err-line)");
    expect(card.className).not.toContain("outline-(--flow-border)");
  });

  it("keeps the card stroke on a warn reason", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("waiting_for_you", []));
    expect(card.className).toContain("outline-(--flow-border)");
    expect(card.className).not.toContain("outline-(--flow-err-line)");
  });

  it("keeps the card stroke on an alert card whose reason is err", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0" })));
    expect(card.querySelector("[data-reason]")?.className).toContain("text-(--flow-err)");
    expect(card.className).toContain("outline-(--flow-border)");
    expect(card.className).not.toContain("outline-(--flow-err-line)");
  });

  it("draws a selected err card with the 1.5 px accent stroke in place of the err line, and keeps its reason err", async () => {
    fakeDaemon({});
    await renderApp(
      <Shell.Provider value={noShell}>
        <FlowCard card={sessionCard("stuck", [])} now={NOW} projects={projects} machines={[]} typical={undefined} selected />
      </Shell.Provider>,
      "/",
    );
    const card = screen.getByRole("article");
    expect(card.className).toContain("outline-[1.5px]");
    expect(card.className).toContain("outline-(--flow-accent)");
    expect(card.className).not.toContain("outline-(--flow-err-line)");
    expect(reasonOf(card)?.className).toContain("text-(--flow-err)");
  });
});

describe("need you actions", () => {
  const ok = () => new Response(null, { status: 204 });

  it("Retry posts the item's retry", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/retry": ok });
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { id: "r1", retryable: true })]));
    fireEvent.click(within(card).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(daemon.reads.some((c) => c.method === "POST" && c.url === "/api/attention/r1/retry")).toBe(true));
  });

  it("Retry reads Retrying… and dims while the call runs, then Retried and stays off until the item leaves", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon({ "POST /api/attention/:id/retry": () => new Promise<Response>((done) => (answer = done)) });
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { id: "r1", retryable: true })]));
    const retry = within(card).getByRole("button", { name: "Retry" });
    expect(retry.className).toContain("disabled:opacity-60");
    fireEvent.click(retry);
    await waitFor(() => expect(retry.textContent).toBe("Retrying…"));
    expect(retry.hasAttribute("disabled")).toBe(true);
    expect(retry.getAttribute("aria-busy")).toBe("true");
    answer(ok());
    await waitFor(() => expect(retry.textContent).toBe("Retried"));
    expect(retry.hasAttribute("disabled")).toBe(true);
    expect(retry.getAttribute("aria-busy")).toBeNull();
  });

  describe("retry sent", () => {
    const SENT = "Retry sent. The factory takes the issue up on its next pass.";
    const REASON = "Gate failed twice: 2 blockers in the review";

    function withLead(card: Placed, state: SessionState, said?: string): Placed {
      const workspace = view({ id: "w9", name: "fac-42-1", sessions: [sessionView({ id: "s9", terminal: "t9", state, ...(said !== undefined && { said }) })] });
      const machine = machineWith([workspace]);
      const lead = row(state, { terminal: "t9", session: "s9", workspace: "w9", machine });
      return { ...card, workspaces: [{ workspace, machine }], terminals: [lead], lead };
    }

    const stuckWithFailedLead = (items: AttentionItem[]) => withLead(heldCard(heldUp({ run: "o__r__42__1", reason: REASON }), items), "failed");

    let swap: (card: Placed) => void = () => {};

    function Swappable({ first, shell }: { first: Placed; shell: ShellValue }) {
      const [card, setCard] = useState(first);
      useEffect(() => {
        swap = setCard;
      }, []);
      return (
        <Shell.Provider value={shell}>
          <FlowCard card={card} now={NOW} projects={projects} machines={[]} typical={undefined} />
        </Shell.Provider>
      );
    }

    async function showSwappable(card: Placed, shell: Partial<ShellValue> = {}) {
      await renderApp(<Swappable first={card} shell={{ ...noShell, ...shell }} />, "/");
      return () => screen.getByRole("article");
    }

    const sentLine = (card: HTMLElement) => within(card).queryAllByRole("status").find((e) => e.textContent === SENT) ?? null;

    it("a held stuck run card with no item whose lead session failed gives the held run's reason in its RUN · STUCK block, not Failed", async () => {
      fakeDaemon({});
      const card = await showCard(stuckWithFailedLead([]));
      expectRun(card, REASON, "stuck");
    });

    it("a held needs-info run card whose lead session waits with a question gives the question", async () => {
      fakeDaemon({});
      const card = await showCard(withLead(heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "which login page?" }), []), "waiting_for_you", "Ship it now?"));
      expectRun(card, "Ship it now?", "needs_info");
    });

    it("a held needs-info run card whose lead session waits in silence gives the held run's reason in its RUN · NEEDS INFO block", async () => {
      fakeDaemon({});
      const card = await showCard(withLead(heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "which login page?" }), []), "waiting_for_you"));
      expectRun(card, "which login page?", "needs_info");
    });

    it("says the retry was sent once Retry answers and the item leaves the card, with no alert", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]));
      expect(sentLine(card())).toBeNull();
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      act(() => swap(stuckWithFailedLead([])));
      const line = sentLine(card());
      expect(line?.tagName).toBe("P");
      expect(line?.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "text-(--flow-muted)"]));
      expectRun(card(), REASON, "stuck");
      expect(within(card()).queryByRole("alert")).toBeNull();
    });

    it("keeps the sent line on a held card that has no action left once the item leaves", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const held = heldUp({ run: "o__r__42__1", reason: REASON });
      const card = await showSwappable(heldCard(held, [item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      act(() => swap(heldCard(held, [])));
      expect(within(card()).queryByRole("button", { name: "Retry" })).toBeNull();
      expect(sentLine(card())).not.toBeNull();
    });

    it("shows no sent line while the retry is in flight", async () => {
      let answer: (r: Response) => void = () => {};
      fakeDaemon({ "POST /api/attention/:id/retry": () => new Promise<Response>((done) => (answer = done)) });
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect((within(card()).getByRole("button", { name: "Retrying…" }) as HTMLButtonElement).disabled).toBe(true));
      expect(sentLine(card())).toBeNull();
      act(() => answer(ok()));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
    });

    it("shows no sent line after a refused Retry", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
      const card = await showCard(heldCard(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card).getByRole("button", { name: "Retry" }));
      await within(card).findByRole("alert");
      expect(sentLine(card)).toBeNull();
    });

    it("shows no sent line after a Close terminal that went through", async () => {
      const daemon = fakeDaemon({ "POST /api/terminals/:id/close": ok });
      const card = await showCard(sessionCard("failed", [item("setup_failed", { terminal: "t1" })]));
      fireEvent.click(within(card).getByRole("button", { name: "Close terminal" }));
      await waitFor(() => expect(daemon.reads.some((c) => c.method === "POST" && c.url === "/api/terminals/t1/close")).toBe(true));
      await waitFor(() => expect((within(card).getByRole("button", { name: "Close terminal" }) as HTMLButtonElement).disabled).toBe(false));
      expect(sentLine(card)).toBeNull();
    });

    it("drops the sent line once Changes is pressed on the card", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const openChanges = vi.fn();
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]), { openChanges });
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      fireEvent.click(within(card()).getByRole("button", { name: "Changes" }));
      expect(openChanges).toHaveBeenCalledWith("w9");
      await waitFor(() => expect(sentLine(card())).toBeNull());
    });

    it("keeps Retried off for the retried item after Changes drops the sent line, and offers Retry for a new item", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      fireEvent.click(within(card()).getByRole("button", { name: "Changes" }));
      await waitFor(() => expect(sentLine(card())).toBeNull());
      expect((within(card()).getByRole("button", { name: "Retried" }) as HTMLButtonElement).disabled).toBe(true);
      act(() => swap(stuckWithFailedLead([item("run_stuck", { id: "r2", retryable: true })])));
      expect((within(card()).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
    });

    it("drops the sent line once Open is pressed on the card", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      act(() => swap(stuckWithFailedLead([])));
      fireEvent.click(within(card()).getByRole("link", { name: "Open" }));
      await waitFor(() => expect(sentLine(card())).toBeNull());
    });

    it("drops the sent line once the card leaves Need you, so it is gone when the card comes back", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showSwappable(stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]));
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sentLine(card())).not.toBeNull());
      act(() => swap({ ...stuckWithFailedLead([]), column: "building" }));
      expect(sentLine(card())).toBeNull();
      act(() => swap(stuckWithFailedLead([])));
      expect(sentLine(card())).toBeNull();
    });

    it("offers Retry again when the card leaves Need you and comes back with the same item", async () => {
      fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const stuck = () => stuckWithFailedLead([item("run_stuck", { id: "r1", retryable: true })]);
      const card = await showSwappable(stuck());
      fireEvent.click(within(card()).getByRole("button", { name: "Retry" }));
      await within(card()).findByRole("button", { name: "Retried" });
      act(() => swap({ ...stuckWithFailedLead([]), column: "building" }));
      act(() => swap(stuck()));
      expect((within(card()).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
    });
  });

  it("Close terminal closes the item's terminal", async () => {
    const daemon = fakeDaemon({ "POST /api/terminals/:id/close": ok });
    const card = await showCard(sessionCard("failed", [item("setup_failed", { terminal: "t1" })]));
    fireEvent.click(within(card).getByRole("button", { name: "Close terminal" }));
    await waitFor(() => expect(daemon.reads.some((c) => c.method === "POST" && c.url === "/api/terminals/t1/close")).toBe(true));
  });

  it("Changes opens the card's first fleet workspace", async () => {
    fakeDaemon({});
    const openChanges = vi.fn();
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info" }), [item("run_needs_info")]), { openChanges });
    fireEvent.click(within(card).getByRole("button", { name: "Changes" }));
    expect(openChanges).toHaveBeenCalledWith("w9");
  });

  it("Open on a relay card opens what the relay card opens", async () => {
    fakeDaemon({});
    const relay = row("waiting_for_you", { terminal: "vs1", session: "vs1", relay: true });
    const card = await showCard(placed({ key: "hw1", terminals: [relay], lead: relay, items: [item("session_waiting", { id: "ws:vs1", what: "login-fix is waiting for you" })] }));
    expect(hrefOf(card, "Open")).toBe("/terminals/vs1");
  });

  it("shows no Open when there is nothing to open", async () => {
    fakeDaemon({});
    const card = await showCard(placed({ key: "hw1", items: [item("keyboard_held", { what: "You hold: the keyboard" })] }));
    expect(within(card).queryByRole("link", { name: "Open" })).toBeNull();
  });
});

function fleet(machines: MachineView[]): Partial<FleetViewValue> {
  const state = { ...emptyState, synced: true, settings: settings({ projects }) };
  return { state, sent: state, machines, here: ME };
}

const idleWorkspace = (id: string) => view({ id, name: `task-${id}`, sessions: [sessionView({ id: `s-${id}`, terminal: `t-${id}`, state: "idle" })] });

async function showFlow(machines: MachineView[], attention: () => Response) {
  fakeDaemon({ "GET /api/factory": () => json(500, {}), "/api/attention": attention });
  return renderApp(
    withFleet(
      withBoard(
        <Shell.Provider value={noShell}>
          <FlowRoute />
        </Shell.Provider>,
      ),
      fleet(machines),
    ),
    "/",
  );
}

describe("need you read", () => {
  it("joins a session_waiting item from /api/attention to its card", async () => {
    const workspace = view({ sessions: [sessionView({ state: "working", said: "Which base branch?" })] });
    await showFlow([machineWith([workspace])], () => json(200, { items: [item("session_waiting", { terminal: "t1", what: "login-fix is waiting for you" })] }));
    const need = screen.getByRole("region", { name: "Need you" });
    const card = await within(need).findByRole("article", { name: "login-fix" });
    expectReason(card, "Which base branch?", "warn");
  });

  it("says it could not read what needs you, and still shows session cards", async () => {
    const workspace = view({ sessions: [sessionView({ state: "stuck" })] });
    await showFlow([machineWith([workspace])], () => json(500, { error: "down" }));
    const need = screen.getByRole("region", { name: "Need you" });
    const notice = await within(need).findByText("Could not read what needs you");
    expect(notice.className).toContain("text-(--flow-err)");
    expect(within(need).getByRole("article", { name: "login-fix" })).toBeDefined();
  });
});

describe("need you attention poll", () => {
  afterEach(() => vi.useRealTimers());

  it("shows a new item within 5 seconds of it being raised", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const lists: AttentionItem[][] = [[], [item("session_waiting", { terminal: "t1", what: "login-fix is waiting for you" })]];
    let reads = 0;
    const answer = () => {
      const items = lists[Math.min(reads, lists.length - 1)];
      reads += 1;
      return json(200, { items });
    };
    const workspace = view({ sessions: [sessionView({ state: "working", said: "Which base branch?" })] });
    await showFlow([machineWith([workspace])], answer);
    await waitFor(() => expect(reads).toBe(1));
    const need = () => screen.queryByRole("region", { name: "Need you" });
    expect(need() && within(need()!).queryByRole("article", { name: "login-fix" })).toBeFalsy();
    expect(ATTENTION_EVERY).toBeLessThan(5000);
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(reads).toBe(2));
    expect(await within(screen.getByRole("region", { name: "Need you" })).findByRole("article", { name: "login-fix" })).toBeDefined();
  });
});

describe("flow link name", () => {
  async function showBar(machines: MachineView[], attention: () => Response = () => json(200, { items: [] })) {
    fakeDaemon({ "/api/attention": attention });
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <Bar />
        </Shell.Provider>,
        fleet(machines),
      ),
      "/",
    );
  }

  it("is Flow when nothing needs you", async () => {
    await showBar([machineWith([])]);
    await waitFor(() => expect(screen.getByRole("link", { name: "Flow" })).toBeDefined());
  });

  it("names one card in the singular, with no visible badge", async () => {
    await showBar([machineWith([idleWorkspace("w1")])]);
    const link = await screen.findByRole("link", { name: "Flow, 1 needs you" });
    expect(link.textContent).toBe("Flow");
  });

  it("names three cards in the plural", async () => {
    await showBar([machineWith([idleWorkspace("w1"), idleWorkspace("w2"), idleWorkspace("w3")])]);
    const link = await screen.findByRole("link", { name: "Flow, 3 need you" });
    expect(link.textContent).toBe("Flow");
  });

  it("names the read error, never a lower count", async () => {
    await showBar([machineWith([idleWorkspace("w1")])], () => json(500, { error: "down" }));
    const link = await screen.findByRole("link", { name: "Flow, could not read what needs you" });
    expect(link.textContent).toBe("Flow");
  });
});

describe("flow link badge off the board", () => {
  const needsMark = "min-w-4 rounded-full px-1 text-center text-[10px] leading-4 font-semibold tabular-nums bg-amber-400 text-neutral-950".split(" ");

  async function showBarAt(path: string, machines: MachineView[], attention: () => Response = () => json(200, { items: [] })) {
    fakeDaemon({ "/api/attention": attention });
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <Bar />
        </Shell.Provider>,
        fleet(machines),
      ),
      path,
    );
  }

  const badgeOf = (link: HTMLElement) => link.querySelector("[aria-hidden]") as HTMLElement | null;

  it.each(["/machines", "/settings", "/terminals/t1"])("shows the count in the needs mark on %s", async (path) => {
    await showBarAt(path, [machineWith([idleWorkspace("w1"), idleWorkspace("w2")])]);
    const link = await screen.findByRole("link", { name: "Flow, 2 need you" });
    const badge = badgeOf(link);
    expect(badge?.textContent).toBe("2");
    expect(badge?.className.split(/\s+/)).toEqual(expect.arrayContaining(needsMark));
    expect(link.textContent).toBe("Flow2");
  });

  it("names one card in the singular beside its badge", async () => {
    await showBarAt("/machines", [machineWith([idleWorkspace("w1")])]);
    const link = await screen.findByRole("link", { name: "Flow, 1 needs you" });
    expect(badgeOf(link)?.textContent).toBe("1");
  });

  it("shows ! when the attention read failed", async () => {
    await showBarAt("/machines", [machineWith([idleWorkspace("w1")])], () => json(500, { error: "down" }));
    const link = await screen.findByRole("link", { name: "Flow, could not read what needs you" });
    expect(badgeOf(link)?.textContent).toBe("!");
    expect(badgeOf(link)?.className.split(/\s+/)).toEqual(expect.arrayContaining(needsMark));
  });

  it("shows no badge when nothing needs you", async () => {
    await showBarAt("/machines", [machineWith([])]);
    await waitFor(() => expect(screen.getByRole("link", { name: "Flow" })).toBeDefined());
    const link = screen.getByRole("link", { name: "Flow" });
    expect(badgeOf(link)).toBeNull();
    expect(link.textContent).toBe("Flow");
  });

  describe("needs handed in", () => {
    it("shows the needs it is handed in the needs mark, not a count of its own", async () => {
      fakeDaemon({ "/api/attention": () => json(200, { items: [] }) });
      await renderApp(
        withFleet(
          <Shell.Provider value={noShell}>
            <FlowTopBar needs={{ count: 4, unread: false, words: "4 need you" }} />
          </Shell.Provider>,
          fleet([machineWith([])]),
        ),
        "/machines",
      );
      const link = await screen.findByRole("link", { name: "Flow, 4 need you" });
      expect(badgeOf(link)?.textContent).toBe("4");
      expect(badgeOf(link)?.className.split(/\s+/)).toEqual(expect.arrayContaining(needsMark));
    });
  });

  it("shows no badge on the board itself", async () => {
    await showBarAt("/", [machineWith([idleWorkspace("w1"), idleWorkspace("w2")])]);
    const link = await screen.findByRole("link", { name: "Flow, 2 need you" });
    expect(badgeOf(link)).toBeNull();
    expect(link.textContent).toBe("Flow");
  });

  it.each(["/factory", "/shipping", "/settingsx", "/directorx"])("shows no badge on %s, a path no route knows, where the board shows", async (path) => {
    await showBarAt(path, [machineWith([idleWorkspace("w1"), idleWorkspace("w2")])]);
    const link = await screen.findByRole("link", { name: "Flow, 2 need you" });
    expect(badgeOf(link)).toBeNull();
    expect(link.className.split(/\s+/)).toContain("font-semibold");
    expect(screen.getByRole("link", { name: "Settings" }).className.split(/\s+/)).not.toContain("font-semibold");
    expect(screen.getByRole("link", { name: "Machines" }).className.split(/\s+/)).not.toContain("font-semibold");
    expect(screen.getByRole("link", { name: "Director" }).className.split(/\s+/)).not.toContain("font-semibold");
  });

  it("takes the Flow link and the Foundry mark to /", async () => {
    await showBarAt("/machines", [machineWith([])]);
    await waitFor(() => expect(screen.getByRole("link", { name: "Flow" })).toBeDefined());
    expect(screen.getByRole("link", { name: "Flow" }).getAttribute("href")).toBe("/");
    expect(screen.getByRole("link", { name: "Foundry" }).getAttribute("href")).toBe("/");
  });
});

describe("need you review fixes", () => {
  const ok = () => new Response(null, { status: 204 });
  const runRow = row("working", { terminal: "t7", session: "s7", workspace: "w9" });
  const heldWithLead = (held: HeldUp, items: AttentionItem[]): Placed => ({ ...heldCard(held, items), terminals: [runRow], lead: runRow });

  it.each(["gate_infra", "foreign_claim"])("%s with no project names itself project after the machine chip", async (kind) => {
    fakeDaemon({});
    const card = await showCard(alertCard(item(kind, { project: null })));
    expect(within(card).getByText("studio")).toBeDefined();
    expect(within(card).getByText("project").className).toContain("text-(--flow-muted)");
    expect(within(card).queryByText("machine")).toBeNull();
  });

  it("shows the project chip before the project word", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0" })));
    const chip = within(card).getByText(letters("foundry"));
    const word = within(card).getByText("project");
    expect(chip.compareDocumentPosition(word) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("run_stuck on a run card with a lead terminal shows Retry primary, Changes, and no Open", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { retryable: true })]));
    expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Retry" }))).toBe(true);
  });

  it("run_needs_info on a run card with a lead terminal shows only Changes, primary", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1", kind: "needs_info" }), [item("run_needs_info")]));
    expect(actionsOf(card)).toEqual(["Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Changes" }))).toBe(true);
  });

  it("run_stuck whose item names a terminal shows Retry primary, Changes, and no Open", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { retryable: true, terminal: "t7" })]));
    expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Retry" }))).toBe(true);
  });

  it("run_needs_info whose item names a terminal shows only Changes, primary", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1", kind: "needs_info" }), [item("run_needs_info", { terminal: "t7" })]));
    expect(actionsOf(card)).toEqual(["Changes"]);
    expect(primary(within(card).getByRole("button", { name: "Changes" }))).toBe(true);
  });

  it("keeps Open secondary beside a primary Open Settings when the item names a terminal", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("factory_idle", { project: "p0", terminal: "t7" })));
    expect(actionsOf(card)).toEqual(["Open", "Open Settings"]);
    expect(secondary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(primary(within(card).getByRole("link", { name: "Open Settings" }))).toBe(true);
  });

  it("gate_infra whose item names a terminal shows only Open, primary, and no Open Settings", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("gate_infra", { project: "p0", terminal: "t7", what: "A gate of the factory's run of o/r#42 could not run at all: the review round could not build the diff to review (exit 3); it failed once and tries again on the next pass" })));
    expectReason(card, "the review round could not build the diff to review (exit 3); it failed once and tries again on the next pass", "err");
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(primary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(hrefOf(card, "Open")).toBe("/terminals/t7");
    expect(within(card).queryByRole("link", { name: "Open Settings" })).toBeNull();
  });

  it("gate_infra on a run card with a lead terminal shows Open to the lead, primary, and no Open Settings", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1" }), [item("gate_infra", { project: "p0" })]));
    expect(actionsOf(card)).toEqual(["Open"]);
    expect(primary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(hrefOf(card, "Open")).toBe("/terminals/t7");
    expect(within(card).queryByRole("link", { name: "Open Settings" })).toBeNull();
  });

  it("gate_infra with no terminal shows no Open Settings and no actions", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("gate_infra", { project: "p0" })));
    expect(within(card).queryByRole("link", { name: "Open Settings" })).toBeNull();
    expect(actionsOf(card)).toEqual([]);
  });

  it("marks the Flow attention read stale after a Dismiss", async () => {
    fakeDaemon({ "POST /api/attention/:id/dismiss": ok });
    const { client } = await renderApp(
      <Shell.Provider value={noShell}>
        <FlowCard card={alertCard(item("setting_overwritten", { id: "d1" }))} now={NOW} projects={projects} machines={[]} typical={undefined} />
      </Shell.Provider>,
      "/",
    );
    client.setQueryData(flowAttentionKey, []);
    confirmDismiss(screen.getByRole("article"));
    await waitFor(() => expect(client.getQueryState(flowAttentionKey)?.isInvalidated).toBe(true));
  });

  it("keeps the second item's Retry, with only the first item's action primary", async () => {
    fakeDaemon({});
    const card = await showCard(heldWithLead(heldUp({ run: "o__r__42__1" }), [item("keyboard_held", { id: "a", terminal: "t7" }), item("run_stuck", { id: "b", retryable: true })]));
    expect(actionsOf(card)).toEqual(["Open", "Retry", "Changes"]);
    expect(primary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(secondary(within(card).getByRole("button", { name: "Retry" }))).toBe(true);
  });

  it("keeps the second item's Close terminal", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("failed", [item("session_failed", { id: "a", terminal: "t1" }), item("setup_failed", { id: "b", terminal: "t1" })]));
    expect(actionsOf(card)).toEqual(["Open", "Close terminal"]);
  });

  it("shows why a refused Retry failed", async () => {
    fakeDaemon({ "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { id: "r1", retryable: true })]));
    fireEvent.click(within(card).getByRole("button", { name: "Retry" }));
    const alert = await within(card).findByRole("alert");
    expect(alert.textContent).toBe("the run already moved on");
    expect(alert.className).toContain("text-(--flow-err)");
  });

  it("gives focus back to Retry when its refusal arrives, after the browser dropped it from the disabled button", async () => {
    fakeDaemon({ "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1" }), [item("run_stuck", { id: "r1", retryable: true })]));
    const retry = within(card).getByRole("button", { name: "Retry" });
    retry.focus();
    fireEvent.click(retry);
    retry.blur();
    expect(document.activeElement).toBe(document.body);
    await within(card).findByRole("alert");
    await waitFor(() => expect(document.activeElement).toBe(within(card).getByRole("button", { name: "Retry" })));
  });

  it.each([
    ["stuck", "err", "outline-(--flow-err-line)"],
    ["needs_info", "warn", "outline-(--flow-border)"],
  ] as const)("a %s held run with no item gives its reason in its RUN block headed in %s", async (kind, tone, stroke) => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", kind, reason: "the held reason" }), []));
    expectRun(card, "the held reason", kind);
    expect(runOf(card)?.firstElementChild?.className).toContain(`text-(--flow-${tone})`);
    expect(card.className).toContain(stroke);
  });

  it("keeps the count and shows no notice when a later read fails", async () => {
    let calls = 0;
    const answer = () => {
      calls += 1;
      return calls === 1 ? json(200, { items: [] }) : json(500, { error: "down" });
    };
    fakeDaemon({ "/api/attention": answer });
    await renderApp(
      withFleet(
        withBoard(
          <Shell.Provider value={noShell}>
            <Bar />
            <FlowRoute />
          </Shell.Provider>,
        ),
        fleet([machineWith([idleWorkspace("w1")])]),
      ),
      "/",
    );
    await screen.findByRole("link", { name: "Flow, 1 needs you" });
    await waitFor(() => expect(calls).toBeGreaterThan(1), { timeout: 5000 });
    await new Promise((done) => setTimeout(done, 50));
    expect(screen.getByRole("link", { name: "Flow, 1 needs you" })).toBeDefined();
    expect(screen.queryByText("Could not read what needs you")).toBeNull();
  });
});

describe("need you actions on a phone", () => {
  const classes = (e: HTMLElement) => e.className.split(" ");

  it("makes every action 40px tall below md, and only the primary one grows to fill the row", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: "o__r__42__1", reason: "gate red three times" }), [item("run_stuck", { retryable: true, issue_url: "https://github.com/o/r/issues/42" })]));
    const retry = within(card).getByRole("button", { name: "Retry" });
    const changes = within(card).getByRole("button", { name: "Changes" });
    expect(retry.hasAttribute("data-primary")).toBe(true);
    expect(classes(retry)).toContain("max-md:h-10");
    expect(classes(changes)).toContain("max-md:h-10");
    expect(classes(retry)).toContain("max-md:flex-1");
    expect(classes(changes)).not.toContain("max-md:flex-1");
    expect(classes(retry)).toContain("h-[26px]");
  });

  it("gives a primary link the same phone height and growth", async () => {
    fakeDaemon({});
    const card = await showCard(sessionCard("waiting_for_you", [item("session_waiting", { terminal: "t1" })]));
    const open = within(card).getByRole("link", { name: "Open" });
    expect(classes(open)).toContain("max-md:h-10");
    expect(classes(open)).toContain("max-md:flex-1");
  });
});

describe("director on the need you card", () => {
  const ok = () => new Response(null, { status: 204 });
  const RUN = "o__r__42__1";
  const ANSWER = "1. Keep the bill amounts.\n2. Yes, reseed the Late tab too.";
  type Draft = NonNullable<HeldUp["draft"]>;

  const drafted = (extra: Partial<Draft> = {}): Draft => ({
    kind: "needs_info",
    state: "drafted",
    answer: { text: ANSWER, citations: [{ kind: "learning", number: 7 }, { kind: "learning", number: 22 }, { kind: "learning", number: 7 }, { kind: "read", path: "seed.php" }], learnings: [{ number: 7, text: "Seed data follows the last quarter" }] },
    ...extra,
  });

  const asked = (draft: Draft | undefined, id = "n1") =>
    heldCard(heldUp({ run: RUN, kind: "needs_info", reason: "Seeded bills exceed advised funding", ...(draft && { draft }) }), [item("run_needs_info", { id, issue_url: "https://github.com/o/r/issues/42" })]);

  const blockOf = (card: HTMLElement) => card.querySelector("[data-director]") as HTMLElement | null;
  const posted = (daemon: ReturnType<typeof fakeDaemon>, url: string) => daemon.reads.some((c) => c.method === "POST" && c.url === url);

  it("still shows a drafted answer with not sent, and no Send answer or Leave, on a card whose run_needs_info item has not arrived", async () => {
    fakeDaemon({});
    const card = await showCard(heldCard(heldUp({ run: RUN, kind: "needs_info", reason: "Seeded bills exceed advised funding", draft: drafted() }), []));
    const block = blockOf(card)!;
    expect(block.getAttribute("data-director")).toBe("drafted");
    expect(block.textContent).toContain("DIRECTOR · DRAFT ANSWER");
    expect(block.textContent).toContain(ANSWER);
    expect(block.textContent).toContain("not sent");
    expect(within(card).queryByRole("button", { name: "Send answer" })).toBeNull();
    expect(within(card).queryByRole("button", { name: "Leave" })).toBeNull();
  });

  it("shows a drafted answer under the reason, headed DIRECTOR · DRAFT ANSWER, with the learnings it cites and not sent", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted()));
    const block = blockOf(card)!;
    expect(block.getAttribute("data-director")).toBe("drafted");
    expect(block.textContent).toContain("DIRECTOR · DRAFT ANSWER");
    expect(block.textContent).toContain(ANSWER);
    expect(block.textContent).toContain("from 2 learnings · not sent");
    expect(reasonOf(card)).toBeNull();
    expect(runOf(card)!.nextElementSibling).toBe(block);
  });

  it("says not sent alone when the draft cites no learning", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted({ answer: { text: ANSWER, citations: [{ kind: "issue" }] } })));
    const foot = blockOf(card)!.querySelector("[data-director-foot]");
    expect(foot?.textContent).toBe("not sent");
  });

  it("says from 1 learning for a single learning", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted({ answer: { text: ANSWER, citations: [{ kind: "learning", number: 3 }] } })));
    expect(blockOf(card)!.querySelector("[data-director-foot]")?.textContent).toBe("from 1 learning · not sent");
  });

  it("shows the record's reason in a drafted block when a post did not land", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted({ reason: "GitHub answered 502" })));
    expect(blockOf(card)!.textContent).toContain("GitHub answered 502");
  });

  it("offers Send answer as the primary button, then Edit and Leave, and no Changes", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted()));
    expect(actionsOf(card)).toEqual(["Send answer", "Edit", "Leave"]);
    expect(primary(within(card).getByRole("button", { name: "Send answer" }))).toBe(true);
    expect(secondary(within(card).getByRole("button", { name: "Leave" }))).toBe(true);
  });

  it("tells a screen reader it is the Director's draft answer before the text", async () => {
    fakeDaemon({});
    const card = await showCard(asked(drafted()));
    const block = blockOf(card)!;
    const said = block.querySelector(".sr-only");
    expect(said?.textContent).toBe("Director's draft answer");
    expect(block.textContent!.indexOf("Director's draft answer")).toBeLessThan(block.textContent!.indexOf(ANSWER));
  });

  it("Send answer posts the item's send", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const card = await showCard(asked(drafted()));
    fireEvent.click(within(card).getByRole("button", { name: "Send answer" }));
    await waitFor(() => expect(posted(daemon, "/api/attention/n1/send")).toBe(true));
    expect(posted(daemon, "/api/attention/n1/leave")).toBe(false);
  });

  it("Leave posts the item's leave", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
    const card = await showCard(asked(drafted()));
    fireEvent.click(within(card).getByRole("button", { name: "Leave" }));
    await waitFor(() => expect(posted(daemon, "/api/attention/n1/leave")).toBe(true));
    expect(posted(daemon, "/api/attention/n1/send")).toBe(false);
  });

  it("marks the pressed button busy and disables both while the call runs", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon({ "POST /api/attention/:id/send": () => new Promise<Response>((done) => (answer = done)) });
    const card = await showCard(asked(drafted()));
    const send = within(card).getByRole("button", { name: "Send answer" });
    const leave = within(card).getByRole("button", { name: "Leave" });
    fireEvent.click(send);
    await waitFor(() => expect(send.getAttribute("aria-busy")).toBe("true"));
    expect((send as HTMLButtonElement).disabled).toBe(true);
    expect((leave as HTMLButtonElement).disabled).toBe(true);
    expect(leave.getAttribute("aria-busy")).toBeNull();
    act(() => answer(ok()));
    await waitFor(() => expect(send.getAttribute("aria-busy")).toBeNull());
  });

  it.each(["Send answer", "Leave"])("offers no second call after %s succeeds while the draft still reads drafted", async (pressed) => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/attention/:id/leave": ok });
    const card = await showCard(asked(drafted()));
    const send = within(card).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    const leave = within(card).getByRole("button", { name: "Leave" }) as HTMLButtonElement;
    const button = pressed === "Leave" ? leave : send;
    fireEvent.click(button);
    await waitFor(() => expect(button.getAttribute("aria-busy")).toBeNull());
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST").length).toBe(1));
    expect(send.disabled).toBe(true);
    expect(leave.disabled).toBe(true);
    fireEvent.click(send);
    fireEvent.click(leave);
    await new Promise((done) => setTimeout(done, 50));
    expect(daemon.reads.filter((c) => c.method === "POST").length).toBe(1);
  });

  async function showLive(start: Placed) {
    function Live() {
      const [shown, setShown] = useState(start);
      useEffect(() => {
        const take = (event: Event) => setShown((event as CustomEvent<Placed>).detail);
        window.addEventListener("swap-card", take);
        return () => window.removeEventListener("swap-card", take);
      }, []);
      return <FlowCard card={shown} now={NOW} projects={projects} machines={[]} typical={undefined} />;
    }
    await renderApp(
      <Shell.Provider value={noShell}>
        <Live />
      </Shell.Provider>,
      "/",
    );
    return { card: () => screen.getByRole("article"), swap: (next: Placed) => act(() => void window.dispatchEvent(new CustomEvent("swap-card", { detail: next }))) };
  }

  it("offers Send answer again, and a second press posts, once a sent draft comes back drafted with a reason", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const live = await showLive(asked(drafted()));
    fireEvent.click(within(live.card()).getByRole("button", { name: "Send answer" }));
    await waitFor(() => expect((within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(true));
    await waitFor(() => expect(within(live.card()).getByRole("button", { name: "Send answer" }).getAttribute("aria-busy")).toBeNull());
    live.swap(asked({ kind: "needs_info", state: "sending" }));
    live.swap(asked(drafted({ reason: "GitHub answered 502" })));
    const send = within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    expect((within(live.card()).getByRole("button", { name: "Leave" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("offers Send answer again, with no sent line, when a send that could not post brings the draft back with the same reason", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const notReached = drafted({ reason: "The post did not reach GitHub. Send again." });
    const live = await showLive(asked(notReached));
    fireEvent.click(within(live.card()).getByRole("button", { name: "Send answer" }));
    await within(live.card()).findByRole("status");
    live.swap(asked({ kind: "needs_info", state: "sending" }));
    live.swap(asked(notReached));
    const send = within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    expect(within(live.card()).queryByRole("status")).toBeNull();
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("offers Send answer again, with no sent line, when a send that could not post brings the draft straight back with the same reason at a newer version", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const notReached = (version: number) => drafted({ reason: "The post did not reach GitHub. Send again.", version });
    const live = await showLive(asked(notReached(4)));
    fireEvent.click(within(live.card()).getByRole("button", { name: "Send answer" }));
    await within(live.card()).findByRole("status");
    live.swap(asked(notReached(4)));
    expect((within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(true);
    live.swap(asked(notReached(6)));
    const send = within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    expect((within(live.card()).getByRole("button", { name: "Leave" }) as HTMLButtonElement).disabled).toBe(false);
    expect(within(live.card()).queryByRole("status")).toBeNull();
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("offers Send answer again when the draft moved on before the send's answer arrived and came back with the same reason", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon({ "POST /api/attention/:id/send": () => new Promise<Response>((done) => (answer = done)) });
    const notReached = drafted({ reason: "The post did not reach GitHub. Send again." });
    const live = await showLive(asked(notReached));
    fireEvent.click(within(live.card()).getByRole("button", { name: "Send answer" }));
    await waitFor(() => expect(within(live.card()).getByRole("button", { name: "Send answer" }).getAttribute("aria-busy")).toBe("true"));
    live.swap(asked({ kind: "needs_info", state: "sending" }));
    act(() => answer(ok()));
    await waitFor(() => expect(within(live.card()).queryByRole("button", { name: "Send answer" })).toBeNull());
    live.swap(asked(notReached));
    await waitFor(() => expect((within(live.card()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(false));
    expect(within(live.card()).queryByRole("status")).toBeNull();
  });

  it.each([
    ["Send answer", "send", "Answer sent. The Director comments on the issue and sets factory:ready."],
    ["Leave", "leave", "Draft left. Answer on the issue yourself."],
  ])("says what happened under the buttons once %s succeeds", async (name, call, said) => {
    fakeDaemon({ [`POST /api/attention/:id/${call}`]: ok });
    const card = await showCard(asked(drafted()));
    expect(within(card).queryByRole("status")).toBeNull();
    fireEvent.click(within(card).getByRole("button", { name }));
    const status = await within(card).findByRole("status");
    expect(status.textContent).toBe(said);
    const actions = card.querySelector("[data-actions]")!;
    expect(actions.compareDocumentPosition(status) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("drops the sent line once the draft moves on", async () => {
    fakeDaemon({ "POST /api/attention/:id/send": ok });
    const live = await showLive(asked(drafted()));
    fireEvent.click(within(live.card()).getByRole("button", { name: "Send answer" }));
    await within(live.card()).findByRole("status");
    live.swap(asked({ kind: "needs_info", state: "sending" }));
    await waitFor(() => expect(within(live.card()).queryByRole("status")).toBeNull());
  });

  it("offers Send answer again after a refused send", async () => {
    fakeDaemon({ "POST /api/attention/:id/send": () => json(409, { error: "the draft moved on" }) });
    const card = await showCard(asked(drafted()));
    fireEvent.click(within(card).getByRole("button", { name: "Send answer" }));
    await within(card).findByRole("alert");
    expect((within(card).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows a refused send's reason under the buttons", async () => {
    fakeDaemon({ "POST /api/attention/:id/send": () => json(409, { error: "the draft moved on" }) });
    const card = await showCard(asked(drafted()));
    fireEvent.click(within(card).getByRole("button", { name: "Send answer" }));
    const alert = await within(card).findByRole("alert");
    expect(alert.textContent).toBe("the draft moved on");
    const actions = card.querySelector("[data-actions]")!;
    expect(actions.compareDocumentPosition(alert) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("shows a refused leave's reason under the buttons", async () => {
    fakeDaemon({ "POST /api/attention/:id/leave": () => json(409, { error: "already sent" }) });
    const card = await showCard(asked(drafted()));
    fireEvent.click(within(card).getByRole("button", { name: "Leave" }));
    expect((await within(card).findByRole("alert")).textContent).toBe("already sent");
  });

  it("shows a draft left for the person in the muted style with its reason, for a screen reader too, and no new button", async () => {
    fakeDaemon({});
    const card = await showCard(asked({ kind: "needs_info", state: "left_for_person", reason: "A product call the issue does not settle" }));
    const block = blockOf(card)!;
    expect(block.getAttribute("data-director")).toBe("left_for_person");
    expect(block.textContent).toContain("DIRECTOR · LEFT FOR YOU");
    expect(block.textContent).toContain("A product call the issue does not settle");
    expect(block.querySelector(".sr-only")?.textContent).toBe("Left for you by the Director");
    expect(block.innerHTML).toContain("--flow-muted");
    expect(block.innerHTML).not.toContain("--flow-accent-text");
    expect(actionsOf(card)).not.toContain("Send answer");
    expect(actionsOf(card)).not.toContain("Leave");
  });

  const STATES: [string, string][] = [
    ["waiting", "DIRECTOR · WAITING"],
    ["drafting", "DIRECTOR · DRAFTING"],
    ["sending", "DIRECTOR · SENDING"],
    ["posted", "DIRECTOR · SENT"],
    ["readied", "DIRECTOR · SENT"],
    ["dead", "DIRECTOR · DRAFT DROPPED"],
    ["refused", "DIRECTOR · RESTART REFUSED"],
  ];

  it.each(STATES)("shows one %s block headed %s with its reason and no new button", async (state, head) => {
    fakeDaemon({});
    const card = await showCard(asked({ kind: "needs_info", state, reason: `the ${state} reason` }));
    const blocks = card.querySelectorAll("[data-director]");
    expect(blocks).toHaveLength(1);
    expect(blocks[0].textContent).toContain(head);
    expect(blocks[0].textContent).toContain(`the ${state} reason`);
    expect(actionsOf(card)).not.toContain("Send answer");
    expect(actionsOf(card)).not.toContain("Leave");
  });

  it("names the machine a draft is being written on", async () => {
    fakeDaemon({});
    const card = await showCard(asked({ kind: "needs_info", state: "drafting", machine: "foundry-w1" }));
    expect(blockOf(card)!.textContent).toContain("DIRECTOR · DRAFTING");
    expect(blockOf(card)!.textContent).toContain("foundry-w1");
  });

  it("shows a state's block with no reason line when the record has none", async () => {
    fakeDaemon({});
    const card = await showCard(asked({ kind: "needs_info", state: "waiting" }));
    expect(blockOf(card)!.textContent).toBe("DIRECTOR · WAITING");
  });

  async function today() {
    fakeDaemon({});
    const card = await showCard(asked(undefined));
    const shown = { html: htmlOf(card), actions: actionsOf(card) };
    cleanup();
    return shown;
  }

  const htmlOf = (card: HTMLElement) => card.innerHTML.replace(/radix-[^"]+/g, "radix");

  it.each(["left", "not_drafted", "held", "something_new"])("a %s draft leaves the card exactly as it is today", async (state) => {
    const before = await today();
    fakeDaemon({});
    const card = await showCard(asked({ kind: "needs_info", state, reason: "left alone" }));
    expect(blockOf(card)).toBeNull();
    expect(actionsOf(card)).toEqual(before.actions);
    expect(htmlOf(card)).toBe(before.html);
  });

  it("a card with no draft has no director block and keeps its buttons", async () => {
    fakeDaemon({});
    const card = await showCard(asked(undefined));
    expect(blockOf(card)).toBeNull();
    expect(actionsOf(card)).toEqual(["Changes"]);
  });

  describe("director edit", () => {
    const retry = () =>
      heldCard(
        heldUp({ run: RUN, kind: "stuck", reason: "Stuck: CI check test (6) failed", retryable: true, draft: { kind: "stuck_retry", state: "drafted", retry: { reason: "failing on main too", checks: ["test (6)"], commit: "1ab261f" } } }),
        [item("run_stuck", { id: "r1", retryable: true, issue_url: "https://github.com/o/r/issues/42" })],
      );

    it("puts Edit between Send answer and Leave as a secondary button", async () => {
      fakeDaemon({});
      const card = await showCard(asked(drafted()));
      expect(actionsOf(card)).toEqual(["Send answer", "Edit", "Leave"]);
      expect(secondary(within(card).getByRole("button", { name: "Edit" }))).toBe(true);
    });

    it("Edit names the card in the address as the one to open and to edit, and posts nothing", async () => {
      const daemon = fakeDaemon({});
      const { router } = await renderApp(
        <Shell.Provider value={noShell}>
          <FlowCard card={asked(drafted())} now={NOW} projects={projects} machines={[]} typical={undefined} />
        </Shell.Provider>,
        "/",
      );
      fireEvent.click(within(screen.getByRole("article")).getByRole("button", { name: "Edit" }));
      await waitFor(() => expect(router.state.location.search).toEqual({ card: RUN, edit: RUN }));
      expect(daemon.reads.filter((c) => c.method === "POST")).toEqual([]);
    });

    it("offers no Edit on a retry draft", async () => {
      fakeDaemon({});
      const card = await showCard(retry());
      expect(within(card).getByRole("button", { name: "Retry, and post the Director's reason" })).toBeDefined();
      expect(within(card).queryByRole("button", { name: "Edit" })).toBeNull();
    });
  });

  describe("the retry draft", () => {
    const STUCK = "Stuck: CI check test (6) failed on a test this pull request does not touch";
    const REASON = "test (6) is failing on main too, at 1ab261f. Not this run's fault.";
    const RETRY_NAME = "Retry, and post the Director's reason";
    const retryDraft = (extra: Partial<Draft> = {}): Draft => ({
      kind: "stuck_retry",
      state: "drafted",
      retry: { reason: REASON, checks: ["test (6)"], commit: "1ab261f" },
      ...extra,
    });
    const stuck = (draft: Draft | undefined, retryable = true) =>
      heldCard(
        heldUp({
          run: RUN,
          kind: "stuck",
          reason: STUCK,
          retryable,
          ...(draft && { draft }),
        }),
        [
          item("run_stuck", {
            id: "r1",
            retryable,
            issue_url: "https://github.com/o/r/issues/42",
          }),
        ],
      );
    const posts = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((c) => c.method === "POST" && c.url.startsWith("/api/attention/")).map((c) => c.url);

    it("shows the retry reason under the stuck reason, headed DIRECTOR · RETRY DRAFT", async () => {
      fakeDaemon({});
      const card = await showCard(stuck(retryDraft()));
      const block = blockOf(card)!;
      expect(block.getAttribute("data-director")).toBe("drafted");
      expect(block.textContent).toContain("DIRECTOR · RETRY DRAFT");
      expect(block.textContent).toContain(REASON);
      expect(block.textContent).not.toContain("not sent");
      expect(reasonOf(card)).toBeNull();
      expect(runOf(card)!.textContent).toContain(STUCK);
      expect(runOf(card)!.nextElementSibling).toBe(block);
    });

    it("tells a screen reader it is the Director's retry draft before the reason", async () => {
      fakeDaemon({});
      const block = blockOf(await showCard(stuck(retryDraft())))!;
      expect(block.querySelector(".sr-only")?.textContent).toBe("Director's retry draft");
      expect(block.textContent!.indexOf("Director's retry draft")).toBeLessThan(block.textContent!.indexOf(REASON));
    });

    it("shows the record's reason in err when a post did not land", async () => {
      fakeDaemon({});
      const block = blockOf(await showCard(stuck(retryDraft({ reason: "GitHub answered 502" }))))!;
      const line = within(block).getByText("GitHub answered 502");
      expect(line.className).toContain("--flow-err");
    });

    it("offers Retry as the primary button, then Changes, then Leave", async () => {
      fakeDaemon({});
      const card = await showCard(stuck(retryDraft()));
      expect(actionsOf(card)).toEqual(["Retry", "Changes", "Leave"]);
      expect(primary(within(card).getByRole("button", { name: RETRY_NAME }))).toBe(true);
      expect(secondary(within(card).getByRole("button", { name: "Changes" }))).toBe(true);
      expect(secondary(within(card).getByRole("button", { name: "Leave" }))).toBe(true);
    });

    it("offers no Changes when the card has none today", async () => {
      fakeDaemon({});
      const card = await showCard(
        heldCard(
          heldUp({
            run: RUN,
            kind: "stuck",
            reason: STUCK,
            retryable: true,
            draft: retryDraft(),
          }),
          [item("run_stuck", { id: "r1", retryable: true })],
          [],
        ),
      );
      expect(actionsOf(card)).toEqual(["Retry", "Leave"]);
    });

    it("Retry posts the item's send, not its retry", async () => {
      const daemon = fakeDaemon({
        "POST /api/attention/:id/send": ok,
        "POST /api/attention/:id/retry": ok,
      });
      const card = await showCard(stuck(retryDraft()));
      fireEvent.click(within(card).getByRole("button", { name: RETRY_NAME }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/send")).toBe(true));
      expect(posts(daemon)).toEqual(["/api/attention/r1/send"]);
    });

    it("says the retry was sent once Retry succeeds", async () => {
      fakeDaemon({ "POST /api/attention/:id/send": ok });
      const card = await showCard(stuck(retryDraft()));
      fireEvent.click(within(card).getByRole("button", { name: RETRY_NAME }));
      expect((await within(card).findByRole("status")).textContent).toBe("Retry sent. The Director posts the reason on the issue and sets factory:ready.");
    });

    it("Leave posts the item's leave", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
      const card = await showCard(stuck(retryDraft()));
      fireEvent.click(within(card).getByRole("button", { name: "Leave" }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/leave")).toBe(true));
      expect(posts(daemon)).toEqual(["/api/attention/r1/leave"]);
    });

    it("after Leave, the block is gone and the card's Retry is today's button with today's call", async () => {
      const daemon = fakeDaemon({
        "POST /api/attention/:id/leave": ok,
        "POST /api/attention/:id/retry": ok,
      });
      const card = await showCard(stuck(retryDraft()));
      fireEvent.click(within(card).getByRole("button", { name: "Leave" }));
      await waitFor(() => expect(blockOf(card)).toBeNull());
      expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
      expect(within(card).queryByRole("button", { name: RETRY_NAME })).toBeNull();
      expect(within(card).queryByRole("status")).toBeNull();
      const retry = within(card).getByRole("button", {
        name: "Retry",
      }) as HTMLButtonElement;
      expect(retry.disabled).toBe(false);
      fireEvent.click(retry);
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/retry")).toBe(true));
      expect(posts(daemon)).toEqual(["/api/attention/r1/leave", "/api/attention/r1/retry"]);
    });

    it("a left retry draft shows the card as it is today", async () => {
      const before = await stuckToday();
      fakeDaemon({});
      const card = await showCard(stuck(retryDraft({ state: "left" })));
      expect(actionsOf(card)).toEqual(before.actions);
      expect(htmlOf(card)).toBe(before.html);
    });

    it("marks the pressed button busy and disables Retry and Leave while the call runs", async () => {
      let answer: (r: Response) => void = () => {};
      fakeDaemon({
        "POST /api/attention/:id/send": () => new Promise<Response>((done) => (answer = done)),
      });
      const card = await showCard(stuck(retryDraft()));
      const retry = within(card).getByRole("button", {
        name: RETRY_NAME,
      }) as HTMLButtonElement;
      const leave = within(card).getByRole("button", {
        name: "Leave",
      }) as HTMLButtonElement;
      fireEvent.click(retry);
      await waitFor(() => expect(retry.getAttribute("aria-busy")).toBe("true"));
      expect(leave.disabled).toBe(true);
      act(() => answer(json(409, { error: "already sent" })));
      expect((await within(card).findByRole("alert")).textContent).toBe("already sent");
    });

    async function stuckToday(retryable = true) {
      fakeDaemon({});
      const card = await showCard(stuck(undefined, retryable));
      const shown = { html: htmlOf(card), actions: actionsOf(card) };
      cleanup();
      return shown;
    }

    it("a stuck card with no draft keeps today's Retry and its call", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showCard(stuck(undefined));
      expect(blockOf(card)).toBeNull();
      expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
      fireEvent.click(within(card).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/retry")).toBe(true));
      expect(posts(daemon)).toEqual(["/api/attention/r1/retry"]);
    });

    it.each(["left", "not_drafted", "something_new"])("a %s retry draft leaves the stuck card exactly as it is today", async (state) => {
      const before = await stuckToday();
      fakeDaemon({});
      const card = await showCard(stuck(retryDraft({ state, reason: "left alone" })));
      expect(blockOf(card)).toBeNull();
      expect(actionsOf(card)).toEqual(before.actions);
      expect(htmlOf(card)).toBe(before.html);
    });

    it.each(STATES)("a %s retry draft shows its block headed %s and keeps today's Retry and its call", async (state, head) => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/retry": ok });
      const card = await showCard(stuck(retryDraft({ state, reason: `the ${state} reason` })));
      const blocks = card.querySelectorAll("[data-director]");
      expect(blocks).toHaveLength(1);
      expect(blocks[0].textContent).toContain(head);
      expect(blocks[0].textContent).toContain(`the ${state} reason`);
      expect(blocks[0].textContent).not.toContain(REASON);
      expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
      fireEvent.click(within(card).getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/retry")).toBe(true));
    });

    it("a drafted retry on a run the factory does not mark retryable leaves the stuck card exactly as it is today, with no Retry", async () => {
      const before = await stuckToday(false);
      fakeDaemon({});
      const card = await showCard(stuck(retryDraft(), false));
      expect(blockOf(card)).toBeNull();
      expect(actionsOf(card)).toEqual(before.actions);
      expect(htmlOf(card)).toBe(before.html);
      expect(within(card).queryByRole("button", { name: RETRY_NAME })).toBeNull();
      expect(within(card).queryByRole("button", { name: "Retry" })).toBeNull();
    });

    describe("a held retry", () => {
      const WAITS = "Waits for `test (6)` to pass on `main`.";
      const held = (extra: Partial<Draft> = {}) => retryDraft({ state: "held", reason: WAITS, ...extra });

      it("is headed DIRECTOR · RETRY HELD and says what it waits for, in the plain tone, under the retry reason", async () => {
        fakeDaemon({});
        const card = await showCard(stuck(held()));
        const block = blockOf(card)!;
        expect(block.getAttribute("data-director")).toBe("held");
        expect(block.textContent).toContain("DIRECTOR · RETRY HELD");
        expect(block.textContent).toContain(REASON);
        const waits = within(block).getByText(WAITS);
        expect(waits.className).not.toContain("--flow-err");
        expect(waits.className).toContain("--flow-text");
        expect(block.textContent!.indexOf(REASON)).toBeLessThan(block.textContent!.indexOf(WAITS));
        expect(block.textContent).not.toContain("not sent");
      });

      it("offers Retry as the primary button, then Changes, then Leave, as a drafted retry does", async () => {
        fakeDaemon({});
        const card = await showCard(stuck(held()));
        expect(actionsOf(card)).toEqual(["Retry", "Changes", "Leave"]);
        expect(primary(within(card).getByRole("button", { name: RETRY_NAME }))).toBe(true);
      });

      it("Retry posts the item's send at once and says the retry was sent", async () => {
        const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/attention/:id/retry": ok });
        const card = await showCard(stuck(held()));
        fireEvent.click(within(card).getByRole("button", { name: RETRY_NAME }));
        expect((await within(card).findByRole("status")).textContent).toBe("Retry sent. The Director posts the reason on the issue and sets factory:ready.");
        expect(posts(daemon)).toEqual(["/api/attention/r1/send"]);
      });

      it("Leave posts the item's leave and gives the card back its own Retry", async () => {
        const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
        const card = await showCard(stuck(held()));
        fireEvent.click(within(card).getByRole("button", { name: "Leave" }));
        await waitFor(() => expect(blockOf(card)).toBeNull());
        expect(posts(daemon)).toEqual(["/api/attention/r1/leave"]);
        expect(actionsOf(card)).toEqual(["Retry", "Changes"]);
      });

      it("on a run the factory does not mark retryable leaves the stuck card exactly as it is today", async () => {
        const before = await stuckToday(false);
        fakeDaemon({});
        const card = await showCard(stuck(held(), false));
        expect(blockOf(card)).toBeNull();
        expect(actionsOf(card)).toEqual(before.actions);
        expect(htmlOf(card)).toBe(before.html);
      });
    });
  });

  describe("the Up next line", () => {
    const readyOf = (director?: "answered" | "retried" | "unknown") =>
      placed({ key: "p0#42", kind: "ready", column: "next", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Fix login", ready: waitingIssue({ issue: 42, title: "Fix login", ...(director && { director }) }) });
    const lineOf = (card: HTMLElement) => card.querySelector("[data-director-line]") as HTMLElement | null;

    it("says Director answered when the Director answered the stopped run", async () => {
      fakeDaemon({});
      const card = await showCard(readyOf("answered"));
      expect(lineOf(card)?.textContent).toBe("Director answered");
      expect(lineOf(card)?.outerHTML).toContain("--flow-accent-text");
    });

    it("says Director retried when the Director retried the stopped run", async () => {
      fakeDaemon({});
      const card = await showCard(readyOf("retried"));
      expect(lineOf(card)?.textContent).toBe("Director retried");
    });

    it.each([undefined, "unknown"] as const)("shows no line for %s", async (director) => {
      fakeDaemon({});
      const card = await showCard(readyOf(director));
      expect(lineOf(card)).toBeNull();
    });
  });
});

describe("need you removed machine not revoked at the gateway", () => {
  it("is a machine alert in err naming the machine, with Open Settings to this machine", async () => {
    fakeDaemon({});
    const title = "Removed machine not revoked at the gateway";
    const removed = "0b8f6f0e-6f0a-4f0e-9d0e-3f1c2a7b9d11";
    const detail = `machine ${removed} was removed but is still enrolled; revoke it on the gateway`;
    const card = await showCard(alertCard(item("removed_machine_not_revoked", { id: `removed_machine_not_revoked:${removed}`, title, detail, what: `${title}: ${detail}`, todo: `Revoke machine ${removed} on the gateway` })));
    expect(within(card).getByRole("heading", { name: title })).toBeDefined();
    expectReason(card, detail, "err");
    expect(actionsOf(card)).toEqual(["Open Settings"]);
    expect(hrefOf(card, "Open Settings")).toBe(`/settings/machines/${ME}`);
  });
});

describe("resume a scheduled session its limit stopped", () => {
  const HOUR = 60 * 60_000;
  const settled = (extra: Partial<SettledSession> = {}): SettledSession => ({ id: "s7", terminal: "t7", model: "opus", name: "nightly-deps", workspace: "nightly", workspaceId: "w1", state: "finished", since: NOW - HOUR, ...extra });
  const over = (session = "s7", extra: Partial<AttentionItem> = {}) =>
    item("scheduled_over_limit", {
      id: `scheduled_over_limit:${session}`,
      title: "Scheduled session over its limit",
      detail: "nightly-deps on foundry-studio: stopped after 120 minutes; Resume it to carry on",
      ...extra,
    });
  const fleetWith = (sessions: SettledSession[], extra: Partial<MachineView> = {}) => machineWith([view()], { settled: sessions, ...extra });
  const workspaceCard = (machine: MachineView, items: AttentionItem[]) => placed({ key: "w1", workspaces: [{ workspace: machine.workspaces[0], machine }], items });

  const OnItsPage = () => <button onClick={useResume("s7", false).start}>On its page</button>;

  async function show(card: Placed, machine: MachineView, beside?: ReactNode) {
    const onOpen = vi.fn();
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <TerminalActions onOpen={onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
            <FlowCard card={card} now={NOW} projects={projects} machines={[machine]} typical={undefined} />
            {beside}
          </TerminalActions>
        </Shell.Provider>,
        { machines: [machine] },
      ),
      "/",
    );
    return { card: screen.getByRole("article"), onOpen };
  }

  it("offers Resume, primary, on the card of the session's workspace", async () => {
    fakeDaemon({});
    const machine = fleetWith([settled()]);
    const { card } = await show(workspaceCard(machine, [over()]), machine);
    expectReason(card, "nightly-deps on foundry-studio: stopped after 120 minutes; Resume it to carry on", "warn");
    expect(actionsOf(card)).toEqual(["Resume"]);
    expect(primary(within(card).getByRole("button", { name: "Resume" }))).toBe(true);
  });

  it("offers Resume on the alert of a session whose workspace has no card", async () => {
    fakeDaemon({});
    const machine = fleetWith([settled({ workspaceId: "w-gone", archived: true })]);
    const { card } = await show(alertCard(over()), machine);
    expect(actionsOf(card)).toEqual(["Resume"]);
  });

  it("resumes the session, opens its new terminal, and offers no Resume while that runs", async () => {
    let answer: (r: Response) => void = () => {};
    const reply = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    const resumed: string[] = [];
    fakeDaemon({
      "POST /api/sessions/:id/unsettle": (_, url) => {
        resumed.push(url);
        return reply;
      },
    });
    const machine = fleetWith([settled()]);
    const { card, onOpen } = await show(workspaceCard(machine, [over()]), machine);
    fireEvent.click(within(card).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(within(card).queryByRole("button", { name: "Resume" })).toBeNull());
    expect(resumed).toHaveLength(1);
    expect(resumed[0]).toContain("/api/sessions/s7/unsettle");
    expect(onOpen).not.toHaveBeenCalled();
    answer(json(200, { terminal: "t8" }));
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t8"));
  });

  it("offers no Resume while the session's own page resumes it, and offers it again once that is refused", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>((resolve) => (answer = resolve)) });
    const machine = fleetWith([settled()]);
    const { card } = await show(workspaceCard(machine, [over()]), machine, <OnItsPage />);
    expect(actionsOf(card)).toEqual(["Resume"]);
    fireEvent.click(screen.getByRole("button", { name: "On its page" }));
    await waitFor(() => expect(within(card).queryByRole("button", { name: "Resume" })).toBeNull());
    await act(async () => answer(json(409, { error: "the workspace is gone" })));
    await waitFor(() => expect(actionsOf(card)).toEqual(["Resume"]));
  });

  it("offers Resume again, and names the session, when the daemon refuses", async () => {
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(409, { code: "conflict", error: "the workspace is gone" }) });
    const machine = fleetWith([settled()]);
    const { card } = await show(workspaceCard(machine, [over()]), machine);
    fireEvent.click(within(card).getByRole("button", { name: "Resume" }));
    expect(await screen.findByText(/resume nightly-deps/)).toBeDefined();
    await waitFor(() => expect(within(card).getByText("Resume")).toBeDefined());
  });

  it.each<[string, SettledSession[], Partial<MachineView>]>([
    ["is not settled", [], {}],
    ["is not the one settled", [settled({ id: "s8" })], {}],
    ["is on a machine that cannot be reached", [settled()], { status: "offline" }],
    ["belongs to a factory run", [settled({ run: "o__r__42__1" })], {}],
    ["ended more than 7 days ago", [settled({ since: NOW - SETTLED_FOR - HOUR })], {}],
    ["has no time it ended", [settled({ since: undefined })], {}],
  ])("offers no Resume when the session %s", async (_, sessions, extra) => {
    fakeDaemon({});
    const machine = fleetWith(sessions, extra);
    const { card } = await show(alertCard(over()), machine);
    expect(actionsOf(card)).toEqual([]);
  });

  it("offers no Resume on another kind of item that names a settled session", async () => {
    fakeDaemon({});
    const machine = fleetWith([settled()]);
    const { card } = await show(alertCard(item("session_stuck", { id: "session_stuck:s7" })), machine);
    expect(actionsOf(card)).toEqual([]);
  });

  it("keeps Open, second, to the session still working in the workspace", async () => {
    fakeDaemon({});
    const working = sessionCard("working", [over()]);
    const { card } = await show(working, { ...working.workspaces[0].machine!, settled: [settled()] });
    expect(actionsOf(card)).toEqual(["Resume", "Open"]);
    expect(secondary(within(card).getByRole("link", { name: "Open" }))).toBe(true);
    expect(hrefOf(card, "Open")).toBe("/terminals/t1");
  });

  it("names the session on each Resume when two sessions stopped in one workspace", async () => {
    const resumed: string[] = [];
    fakeDaemon({
      "POST /api/sessions/:id/unsettle": (_, url) => {
        resumed.push(url);
        return new Promise<Response>(() => {});
      },
    });
    const machine = fleetWith([settled(), settled({ id: "s8", terminal: "t8", name: "weekly-deps", since: NOW - 3 * HOUR })]);
    const { card } = await show(workspaceCard(machine, [over(), over("s8")]), machine);
    expect(actionsOf(card)).toEqual(["Resume nightly-deps", "Resume weekly-deps"]);
    expect(within(card).getByRole("button", { name: "Resume weekly-deps" }).title).toBe("weekly-deps, ended 3h ago");
    fireEvent.click(within(card).getByRole("button", { name: "Resume weekly-deps" }));
    await waitFor(() => expect(actionsOf(card)).toEqual(["Resume nightly-deps"]));
    expect(resumed).toHaveLength(1);
    expect(resumed[0]).toContain("/api/sessions/s8/unsettle");
  });

  it.each<[string, AttentionItem, string]>([
    ["another scheduled session still running past its limit", over("s9", { detail: "hourly-sync on foundry-studio: still running past 120 minutes" }), "hourly-sync on foundry-studio: still running past 120 minutes"],
    ["a session waiting for an answer", item("session_waiting", { what: "Which branch should I use?" }), "Which branch should I use?"],
  ])("names the session on Resume when the card's reason is about %s", async (_, first, reason) => {
    fakeDaemon({});
    const machine = fleetWith([settled()]);
    const { card } = await show(workspaceCard(machine, [first, over()]), machine);
    expectReason(card, reason, "warn");
    expect(within(card).getByRole("button", { name: "Resume nightly-deps" }).title).toBe("nightly-deps, ended 1h ago");
    expect(within(card).queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("numbers two stopped sessions that share a name", async () => {
    fakeDaemon({});
    const machine = fleetWith([settled({ name: "nightly" }), settled({ id: "s8", terminal: "t8", name: "nightly" })]);
    const { card } = await show(workspaceCard(machine, [over(), over("s8")]), machine);
    expect(actionsOf(card)).toEqual(["Resume nightly 1", "Resume nightly 2"]);
  });

  it("resumes the session when the body of its alert is clicked", async () => {
    const resumed: string[] = [];
    fakeDaemon({
      "POST /api/sessions/:id/unsettle": (_, url) => {
        resumed.push(url);
        return json(200, { terminal: "t8" });
      },
    });
    const machine = fleetWith([settled({ workspaceId: "w-gone", archived: true })]);
    const { card, onOpen } = await show(alertCard(over()), machine);
    fireEvent.click(within(card).getByText("Scheduled session over its limit"));
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t8"));
    expect(resumed).toHaveLength(1);
    expect(resumed[0]).toContain("/api/sessions/s7/unsettle");
  });

  it("gives the focus back to Resume when the daemon refuses", async () => {
    let answer: (r: Response) => void = () => {};
    const reply = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => reply });
    const machine = fleetWith([settled()]);
    const { card } = await show(workspaceCard(machine, [over()]), machine);
    const button = within(card).getByRole("button", { name: "Resume" });
    button.focus();
    fireEvent.click(button);
    await waitFor(() => expect(within(card).queryByRole("button", { name: "Resume" })).toBeNull());
    expect(document.activeElement).toBe(document.body);
    answer(json(409, { code: "conflict", error: "the workspace is gone" }));
    await waitFor(() => expect(document.activeElement).toBe(within(card).getByRole("button", { name: "Resume" })));
  });

  it("leaves the focus where the person moved it while a refused Resume ran", async () => {
    let answer: (r: Response) => void = () => {};
    const reply = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => reply });
    const working = sessionCard("working", [over()]);
    const { card } = await show(working, { ...working.workspaces[0].machine!, settled: [settled()] });
    const button = within(card).getByRole("button", { name: "Resume" });
    button.focus();
    fireEvent.click(button);
    await waitFor(() => expect(within(card).queryByRole("button", { name: "Resume" })).toBeNull());
    const open = within(card).getByRole("link", { name: "Open" });
    open.focus();
    answer(json(409, { code: "conflict", error: "the workspace is gone" }));
    await waitFor(() => expect(within(card).getByRole("button", { name: "Resume" })).toBeDefined());
    expect(document.activeElement).toBe(open);
  });

  it("does not take the focus when Resume comes back after a resume that worked", async () => {
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t8" }) });
    const machine = fleetWith([settled()]);
    const { card, onOpen } = await show(workspaceCard(machine, [over()]), machine);
    const button = within(card).getByRole("button", { name: "Resume" });
    button.focus();
    fireEvent.click(button);
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t8"));
    await waitFor(() => expect(within(card).getByRole("button", { name: "Resume" })).not.toBe(button));
    expect(document.activeElement).toBe(document.body);
  });
});

describe("Dismiss on a Need you card", () => {
  const SESSION = "session_waiting:s1";
  const ok = () => new Response(null, { status: 204 });
  const waiting = () => ({ ...sessionCard("waiting_for_you", [item("session_waiting", { id: SESSION, terminal: "t1" })]), reasons: [SESSION] });
  const posts = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((c) => c.method === "POST").map((c) => decodeURIComponent(c.url));

  it.each<[string, Placed]>([
    ["a session waiting for you", waiting()],
    ["a run with no workspace on the fleet", { ...heldCard(heldUp({ run: "o__r__42__1", kind: "needs_info" }), [], []), reasons: ["run_needs_info:o__r__42__1"] }],
    ["an idle workspace", { ...sessionCard("idle", []), reasons: ["workspace_idle:w1"] }],
    ["a project alert", alertCard(item("factory_idle", { id: "factory_idle:p0", project: "p0" }))],
    ["a fleet alert", alertCard(item("machine_offline", { id: "machine_offline:m2" }))],
  ])("%s has one, never primary", async (_, card) => {
    fakeDaemon({});
    expect(secondary(within(await showCard(card)).getByRole("button", { name: "Dismiss" }))).toBe(true);
  });

  it("asks first, and posts nothing until it is confirmed", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/dismiss": ok });
    const card = await showCard(waiting());
    fireEvent.click(within(card).getByRole("button", { name: "Dismiss" }));
    const dialog = screen.getByRole("dialog", { name: "Dismiss this permanently?" });
    expect(within(dialog).getByText("It won't come back for this project.")).toBeDefined();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(posts(daemon)).toEqual([]);
    expect(within(card).getByRole("button", { name: "Dismiss" })).toBeDefined();
  });

  it("posts a dismiss for each thing that keeps the card, once confirmed", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/dismiss": ok });
    confirmDismiss(await showCard({ ...waiting(), reasons: [SESSION, "session_failed:s2"] }));
    await waitFor(() => expect(posts(daemon)).toEqual([`/api/attention/${SESSION}/dismiss`, "/api/attention/session_failed:s2/dismiss"]));
  });

  it("names no project for a card that has none", async () => {
    fakeDaemon({});
    const card = await showCard(alertCard(item("machine_offline", { id: "machine_offline:m2" })));
    fireEvent.click(within(card).getByRole("button", { name: "Dismiss" }));
    expect(within(screen.getByRole("dialog")).getByText("It won't come back.")).toBeDefined();
  });

  it("shows why a refused one failed", async () => {
    fakeDaemon({ "POST /api/attention/:id/dismiss": () => json(503, { error: "the coordinator runs an older Foundry" }) });
    confirmDismiss(await showCard(waiting()));
    expect((await screen.findByRole("alert")).textContent).toContain("the coordinator runs an older Foundry");
  });

  it("reads the feed again and stays open when only some were sent, and sends them all on the next press", async () => {
    let refused = 0;
    const read = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    const daemon = fakeDaemon({ "POST /api/attention/:id/dismiss": (_: RequestInit, url: string) => (decodeURIComponent(url).includes("session_failed") && refused++ === 0 ? json(503, { error: "the coordinator is away" }) : ok()) });
    confirmDismiss(await showCard({ ...waiting(), reasons: [SESSION, "session_failed:s2"] }));
    const dialog = screen.getByRole("dialog", { name: "Dismiss this permanently?" });
    expect((await within(dialog).findByRole("alert")).textContent).toBe("the coordinator is away");
    expect(posts(daemon)).toEqual([`/api/attention/${SESSION}/dismiss`, "/api/attention/session_failed:s2/dismiss"]);
    expect(read).toHaveBeenCalledWith({ queryKey: flowAttentionKey });
    fireEvent.click(within(dialog).getByRole("button", { name: "Dismiss" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(posts(daemon).at(-1)).toBe("/api/attention/session_failed:s2/dismiss");
    read.mockRestore();
  });

  const FOR_GOOD = "It stays hidden until you restore it, even if it clears and comes back or gives another reason.";
  const THIS_ONE = "This covers only what the card shows now. If it needs you again later, that is a new card, and it shows.";

  it.each<[string, string[], string, string[]]>([
    ["a condition with no time", ["factory_idle:p0"], "Dismiss this permanently?", ["It won't come back for this project.", FOR_GOOD]],
    ["one wait of a session", ["session_waiting:s1@5"], "Dismiss this permanently?", ["It won't come back for this project.", THIS_ONE]],
    ["two things of one time each", ["session_waiting:s1@5", "run_stuck:o__r__42__1@7"], "Dismiss this permanently?", ["It won't come back for this project.", THIS_ONE]],
    ["one wait and a condition with no time", ["session_waiting:s1@5", "factory_idle:p0"], "Dismiss this permanently?", ["It won't come back for this project.", FOR_GOOD]],
  ])("says what is covered for %s, under the same question", async (_, reasons, name, says) => {
    fakeDaemon({});
    const card = await showCard({ ...waiting(), reasons });
    fireEvent.click(within(card).getByRole("button", { name: "Dismiss" }));
    const dialog = screen.getByRole("dialog", { name });
    expect([...dialog.querySelectorAll("p")].map((p) => p.textContent)).toEqual(says);
  });

  it("is not on a card outside Need you", async () => {
    fakeDaemon({});
    const card = await showCard({ ...waiting(), column: "building", items: [], reasons: [] });
    expect(within(card).queryByRole("button", { name: "Dismiss" })).toBeNull();
  });
});
