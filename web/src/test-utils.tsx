import { QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { expect, vi } from "vitest";
import type { Briefs, IssueSearch } from "./api";
import type { AttentionItem } from "./attention/attention";
import { ComposerDraftsProvider } from "./composerDraft";
import { emptyState } from "./fleet";
import { gateView } from "./review-gate-fixtures";
import { FleetViewContext, type FleetViewValue } from "./FleetView";
import { FlowBoardContext, useFlowBoard } from "./flow/useFlowBoard";
import type { CleanupsAnswer, CouncilMembers, CouncilReviewSeats, CouncilVotes, FactoryConfig, MachineList, MergeQueueGate, Placement, PlacementPreview, ReadyPull, ReviewGateView, RunFindings, Shipping, StorageAnswer, UsageAnswer } from "./generated/rest";
import { buttonShape, fieldLook } from "./Modal";
import { createListeners } from "./listeners";
import { makeQueryClient } from "./queryClient";
import { paths, rootSearch } from "./routing";
import type { PageProps } from "./SettingsRow";

export function pageProps(over: Partial<PageProps> = {}): PageProps {
  return {
    state: { ...emptyState, synced: true },
    machines: [],
    here: undefined,
    notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
    ...over,
  };
}

export async function renderApp(ui: ReactNode, path = "/") {
  const root = createRootRoute({ validateSearch: rootSearch, component: () => <>{ui}</> });
  const router = createRouter({
    routeTree: root.addChildren(paths.map((path) => createRoute({ getParentRoute: () => root, path }))),
    history: createMemoryHistory({ initialEntries: [path] }),
  });
  await router.load();
  const client = makeQueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <ComposerDraftsProvider>
        <RouterProvider router={router} />
      </ComposerDraftsProvider>
    </QueryClientProvider>,
  );
  return { ...view, client, router };
}

export function resizable() {
  let wide = true;
  const heard = createListeners();
  const leave = new Map<() => void, () => void>();
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() {
      return wide;
    },
    media: query,
    addEventListener: (_: string, heed: () => void) => leave.set(heed, heard.subscribe(heed)),
    removeEventListener: (_: string, heed: () => void) => leave.get(heed)?.(),
  }));
  return (to: boolean) =>
    act(() => {
      wide = to;
      heard.tell();
    });
}

export type Call = { url: string; method: string; body: unknown };

export function expectButtonShape(element: HTMLElement) {
  const classes = element.className.split(" ");
  expect(classes).toEqual(expect.arrayContaining(buttonShape.split(" ")));
  const borders = classes.filter((c) => /^border-(?!0|2|4)[a-z]/.test(c));
  const hovers = classes.filter((c) => c.startsWith("hover:bg-"));
  expect(borders.length, element.className).toBeLessThanOrEqual(1);
  expect(hovers.length, element.className).toBeLessThanOrEqual(1);
}

export function expectFieldLook(element: HTMLElement) {
  const classes = element.className.split(" ");
  expect(classes).toEqual(expect.arrayContaining(fieldLook.split(" ")));
  expect(classes).not.toContain("focus:outline-none");
}

export type Reply = (init: RequestInit, url: string) => Response | Promise<Response>;
export type Routes = Record<string, Reply>;
export type FakeDaemon = { calls: Call[]; reads: Call[]; answer: (key: string, reply: Reply) => void };

const daemonDefaults: Routes = {
  "/api/briefs": () => json(200, {} satisfies Briefs),
  "/api/attention": () => json(200, { items: [] satisfies AttentionItem[] }),
  "/api/placements": () => json(200, { requests: [] satisfies Placement[] }),
  "/api/placements/preview": () => json(200, { pick: null, room: {}, reasons: [] } satisfies PlacementPreview),
  "/api/machines": () => json(200, { me: "me", machines: [] } satisfies MachineList),
  "/api/machines/:id/usage": () => json(200, { bucket_seconds: 3600, from: 0, to: 3600, points: [] } satisfies UsageAnswer),
  "/api/machines/:id/storage": () => json(200, { measured: null, workspaces: [], unclaimed: [], outside: [] } satisfies StorageAnswer),
  "/api/machines/:id/cleanups": () => json(200, { rows: [], freed: 0 } satisfies CleanupsAnswer),
  "GET /api/council/members": () => json(200, {} satisfies CouncilMembers),
  "GET /api/council/votes": () => json(200, { votes: [] } satisfies CouncilVotes),
  "GET /api/review-gate/settings": () => json(200, gateView() satisfies ReviewGateView),
  "GET /api/council/seats": () => json(200, {} satisfies CouncilReviewSeats),
  "GET /api/projects/:id/factory-config": () => json(200, { text: "", head: "", branch: "main", errors: [] } satisfies FactoryConfig),
  "GET /api/projects/:id/merge-queue": () => json(200, { open: false } satisfies MergeQueueGate),
  "/api/factory/runs/:id/findings": () => json(200, { findings: [] } satisfies RunFindings),
  "/api/factory/runs/:id/pull": () =>
    json(200, { gated: true, mergeable: "mergeable", pr: { number: 7, title: "", url: "https://github.com/o/r/pull/7", state: "open", draft: false, checks: "passing", review: "none" }, base: "main", added: 0, removed: 0, changed: 0, files: [] } satisfies ReadyPull),
  "/api/workspaces/:id/pr": () => json(200, { branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping),
  "POST /api/issues/search": () => json(200, { items: [], skipped: [] } satisfies IssueSearch),
};

function routeFor(routes: Routes, method: string, url: string): Reply | undefined {
  const segments = url.split(/[?#]/, 1)[0].split("/");
  const fits = (key: string) => {
    const [want, path] = key.includes(" ") ? key.split(" ", 2) : [undefined, key];
    if (want !== undefined && want !== method) return false;
    const pattern = path.split("/");
    return pattern.length === segments.length && pattern.every((part, i) => (part.startsWith(":") ? segments[i] !== "" : part === segments[i]));
  };
  const rank = (key: string) => (key.includes(" ") ? 0 : 1) * 1000 + key.split("/").filter((part) => part.startsWith(":")).length;
  const best = Object.keys(routes)
    .filter(fits)
    .sort((a, b) => rank(a) - rank(b))[0];
  return best === undefined ? undefined : routes[best];
}

export function fakeDaemon(routes: Routes, ...answers: (Response | Promise<Response>)[]): FakeDaemon {
  const table: Routes = { ...routes };
  const calls: Call[] = [];
  const reads: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      const call: Call = { url, method, body: typeof init.body !== "string" ? (init.body ?? undefined) : init.body ? JSON.parse(init.body) : undefined };
      reads.push(call);
      const reply = routeFor(table, method, url) ?? routeFor(daemonDefaults, method, url);
      if (reply) return reply(init, url);
      calls.push(call);
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    }),
  );
  const answer = (key: string, reply: Reply) => {
    table[key] = reply;
  };
  return { calls, reads, answer };
}

export function mockFetch(...answers: Response[]): Call[] {
  return fakeDaemon({}, ...answers).calls;
}

export async function endTest() {
  vi.useFakeTimers();
  cleanup();
  await vi.advanceTimersByTimeAsync(60_000);
  vi.useRealTimers();
  vi.unstubAllGlobals();
}

export const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

export class FakeSocket {
  static all: FakeSocket[] = [];
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  readyState = FakeSocket.CONNECTING;
  binaryType = "blob";
  sent: (string | Uint8Array)[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  readonly url: string;

  constructor(url: string) {
    this.url = url;
    FakeSocket.all.push(this);
  }

  send(data: string | Uint8Array) {
    this.sent.push(data);
  }

  close(code?: number, reason = "") {
    if (code !== undefined && code !== 1000 && (code < 3000 || code > 4999)) throw new DOMException(`close code ${code} is not allowed`, "InvalidAccessError");
    if (this.readyState === FakeSocket.CLOSING || this.readyState === FakeSocket.CLOSED) return;
    const failed = this.readyState === FakeSocket.CONNECTING;
    this.readyState = FakeSocket.CLOSING;
    setTimeout(() => {
      if (this.readyState === FakeSocket.CLOSING) this.end(failed ? 1006 : (code ?? 1005), failed ? "" : reason);
    }, 0);
  }

  get live() {
    return this.readyState === FakeSocket.CONNECTING || this.readyState === FakeSocket.OPEN;
  }

  open() {
    this.readyState = FakeSocket.OPEN;
    this.onopen?.();
  }

  deliver(data: string | ArrayBuffer) {
    this.onmessage?.({ data });
  }

  end(code: number, reason = "") {
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.({ code, reason });
  }

  static install() {
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  }

  static last(): FakeSocket {
    const socket = FakeSocket.all.at(-1);
    if (!socket) throw new Error("no socket was opened");
    return socket;
  }
}

export function withFleet(ui: ReactNode, over: Partial<FleetViewValue> = {}) {
  const value: FleetViewValue = {
    sent: { ...emptyState, synced: true },
    state: { ...emptyState, synced: true },
    connected: true,
    link: { tries: 0, retry: () => {} },
    memory: undefined,
    remembering: false,
    stale: false,
    briefs: {},
    here: undefined,
    machines: [],
    now: Date.now(),
    ...over,
  };
  return <FleetViewContext.Provider value={value}>{ui}</FleetViewContext.Provider>;
}

function BoardFrom({ children }: { children: ReactNode }) {
  return <FlowBoardContext.Provider value={useFlowBoard()}>{children}</FlowBoardContext.Provider>;
}

export function withBoard(ui: ReactNode) {
  return <BoardFrom>{ui}</BoardFrom>;
}

export const accountField = (label: string) => screen.getByRole<HTMLButtonElement>("button", { name: new RegExp(`^${label}( |$)`) });

export function accountOptions(label: string) {
  if (!screen.queryByRole("menu", { name: label })) {
    const open = screen.queryByRole("menu");
    if (open) fireEvent.keyDown(open, { key: "Escape" });
    fireEvent.keyDown(accountField(label), { key: "ArrowDown" });
  }
  return [...screen.getByRole("menu", { name: label }).querySelectorAll<HTMLElement>("[role=menuitemradio], [role=menuitemcheckbox]")];
}

const fieldOf: Record<string, string> = { Claude: "Provider", Codex: "Provider", Grok: "Provider", Antigravity: "Provider", "Sign-in": "Account type", "API key": "Account type", Endpoint: "Account type" };

export const optionName = (option: HTMLElement) => document.getElementById(option.getAttribute("aria-labelledby") ?? "")?.textContent;

export const accountOption = (name: string) => {
  const label = fieldOf[name] ?? "Machine";
  const found = accountOptions(label).find((option) => optionName(option) === name);
  if (!found) throw new Error(`no ${name} under ${label}`);
  return found;
};

export const isOff = (option: HTMLElement) => option.getAttribute("aria-disabled") === "true";

export const isPicked = (option: HTMLElement) => option.getAttribute("aria-checked") === "true";

export const pickedIn = (label: string) => accountOptions(label).filter(isPicked);
