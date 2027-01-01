import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import type { AwaySettings } from "./generated/wire";
import { SettingsPage } from "./SettingsPage";
import { ME, OTHER, settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

const overview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };

async function at(path: string, host?: { vims?: { kind: "vims"; login: string; vcpu_limit: number } }) {
  mockFetch(json(200, overview), json(200, overview), json(200, overview));
  const state = { ...emptyState, synced: true, settings: settings({ ...(host && { host }) }) };
  return renderApp(<SettingsPage {...pageProps({ state })} />, path);
}
const nav = () => screen.getByRole("navigation", { name: "Settings" });

describe("SettingsPage integrations", () => {
  it("lists Vims after Credentials with its summary, and marks Vims open at the old Integrations address", async () => {
    await at("/settings/integrations", { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } });
    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links).not.toContain("/settings/integrations");
    expect(links.indexOf("/settings/integrations/vims")).toBe(links.indexOf("/settings/credentials") + 1);
    const vims = within(nav()).getByRole("link", { name: /Vims/ });
    expect(vims.getAttribute("aria-current")).toBe("page");
    expect(vims.getAttribute("href")).toBe("/settings/integrations/vims");
    expect(vims.textContent).toMatch(/^Vims\s*tomkaczocha · 8 vCPU$/);
  });

  it("treats /settings/plugins like any other address there is no page for", async () => {
    await at("/settings/plugins");
    expect(screen.getByRole("heading", { level: 2, name: "Factory" })).toBeDefined();
    expect(within(nav()).getByRole("link", { name: /^Factory/ }).getAttribute("aria-current")).toBe("page");
    expect(screen.queryByText("Plugins")).toBeNull();
  });

  it.each(["/settings/integrations", "/settings/integrations/vims"])("shows the Vims page at %s, with its nav entry marked", async (path) => {
    await at(path);
    expect(screen.getByRole("heading", { name: "Vims" })).toBeDefined();
    expect(screen.getByLabelText("Login")).toBeDefined();
    expect(within(nav()).getByRole("link", { name: /Vims/ }).getAttribute("aria-current")).toBe("page");
  });

  it("says so at the address of an integration there is none of, under Vims", async () => {
    await at("/settings/integrations/nope");
    expect(screen.getByText("No integration nope")).toBeDefined();
    const vims = within(nav()).getByRole("link", { name: /^Vims/ });
    expect(vims.getAttribute("aria-current")).toBeNull();
    expect(vims.hasAttribute("data-open")).toBe(true);
  });

  it.each([
    ["/settings/director", "Director"],
    ["/settings/council", "Council"],
    ["/settings/council-gate", "Council Review Gate"],
    ["/settings/vims", "Vims"],
    ["/settings/integrations/vims", "Vims"],
    ["/settings/integrations/vims#vcpu_limit", "Vims"],
    ["/settings/credentials", "Credentials"],
    ["/settings/integrations", "Vims"],
  ])("opens %s with only its own entry marked open in the menu", async (path, title) => {
    await at(path);
    expect(screen.getByRole("heading", { level: 2, name: title })).toBeDefined();
    const open = nav().querySelectorAll('[aria-current="page"]');
    expect([...open].map((l) => l.querySelector("span")!.textContent)).toEqual([title]);
    expect([...nav().querySelectorAll("[data-open]")].map((l) => l.querySelector("span")!.textContent)).toEqual([title]);
  });

  it("keeps each entry's own address in the menu", async () => {
    await at("/settings/factory");
    expect(within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"))).toEqual(
      ["factory", "projects", "schedules", "machines", "accounts", "skills", "director", "council", "council-gate", "credentials", "integrations/vims", "browser", "labs"].map((at) => `/settings/${at}`),
    );
  });
});

describe("SettingsPage on a phone's tab row", () => {
  it("scrolls the open entry into view on a page under it, where its own list is hidden, and marks it open", async () => {
    const scrolled: Element[] = [];
    const had = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this);
    };
    try {
      mockFetch(json(200, overview), json(200, overview), json(200, overview));
      const machines: MachineView[] = [{ id: "m1", name: "studio", listed: true, status: "online", sample: null, workspaces: [] }];
      await renderApp(<SettingsPage {...pageProps({ state: { ...emptyState, synced: true, settings: settings() }, machines })} />, "/settings/machines/m1");
      const entry = within(nav()).getByRole("link", { name: /^Machines/ });
      expect(scrolled).toContain(entry);
      expect(entry.className.split(" ")).toContain("max-[719px]:bg-(--group-wash)");
      expect(entry.querySelector("span")!.className.split(" ")).toContain("max-[719px]:text-(--group)");
    } finally {
      if (had) Object.defineProperty(Element.prototype, "scrollIntoView", had);
      else delete (Element.prototype as Partial<Element>).scrollIntoView;
    }
  });
});

describe("SettingsPage's All settings on a phone", () => {
  const sample = { load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null };
  const machines = [
    { id: "m1", name: "studio", listed: true, status: "online" as const, acting: true, sample, workspaces: [] },
    { id: "m2", name: "build-box", listed: true, status: "offline" as const, sample, workspaces: [] },
  ];

  async function phone(path: string) {
    mockFetch(json(200, overview), json(200, overview), json(200, overview), json(200, overview));
    const state = { ...emptyState, synced: true, settings: settings({ host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } } }) };
    const view = await renderApp(<SettingsPage {...pageProps({ state, machines })} />, path);
    const trigger = screen.getByRole("button", { name: "All settings" });
    expect(trigger.getAttribute("aria-haspopup")).toBe("dialog");
    fireEvent.click(trigger);
    return { ...view, sheet: await screen.findByRole("dialog", { name: "All settings" }) };
  }

  it("opens every category in a dialog with what it holds now, the machines with their chips and the group names, the open page marked", async () => {
    const { sheet } = await phone("/settings/browser");
    const links = within(sheet).getAllByRole("link");
    const row = document.querySelector<HTMLElement>('nav[aria-label="Settings"]')!;
    expect(links.map((l) => l.getAttribute("href"))).toEqual([...row.querySelectorAll("a")].map((l) => l.getAttribute("href")));
    expect([...sheet.querySelectorAll("p.uppercase")].map((p) => p.textContent)).toEqual(["Operations", "Intelligence", "Review Gates", "Integrations", "Personal"]);
    expect(within(sheet).getByRole("link", { name: /^Machines/ }).textContent).toContain("2 machines · 1 offline");
    expect(within(sheet).getByRole("link", { name: /^build-box/ }).textContent).toContain("offline");
    expect(within(sheet).getByRole("link", { name: /^studio/ }).textContent).toContain("coordinator");
    expect(within(sheet).getByRole("link", { name: /^Vims/ }).textContent).toContain("tomkaczocha · 8 vCPU");
    const open = within(sheet).getByRole("link", { name: /^This browser/ });
    expect(open.getAttribute("aria-current")).toBe("page");
    await waitFor(() => expect(document.activeElement).toBe(open));
    expect(open.textContent).toContain("notifications · system · keys");
    for (const element of [sheet, ...sheet.querySelectorAll("[class]")]) expect(element.getAttribute("class") ?? "").not.toMatch(/(^|\s)hidden(\s|$)/);
  });

  it("opens the page picked in the dialog, even a machine's, and closes the dialog", async () => {
    const { sheet, router } = await phone("/settings/factory");
    fireEvent.click(within(sheet).getByRole("link", { name: /^build-box/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/machines/m2"));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "All settings" })).toBeNull());
  });

  it("is a phone's control: hidden beside the nav column on a wide screen", async () => {
    await at("/settings/factory");
    expect(screen.getByRole("button", { name: "All settings" }).className.split(" ")).toContain("min-[720px]:hidden");
  });
});

describe("SettingsPage AI accounts", () => {
  it("lists AI accounts directly after Machines, summarised from the account records, and shows its page at /settings/accounts", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    const accounts = [
      { id: "a1", owner: "machine-1", provider: "claude" as const, identity: "org/alex@acme.dev", email: "alex@acme.dev", directory: "/h/a1", status: "ready" as const },
      { id: "a2", owner: "machine-1", provider: "claude" as const, identity: "org/ci@acme.dev", email: "ci@acme.dev", directory: "/h/a2", status: "at_limit" as const, at_limit: { session: "s1", name: "fix-login-redirect" } },
    ];
    const state = { ...emptyState, synced: true, accounts, settings: settings() };
    await renderApp(<SettingsPage {...pageProps({ state })} />, "/settings/accounts");

    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/accounts")).toBe(links.indexOf("/settings/machines") + 1);
    const entry = within(nav()).getByRole("link", { name: /^AI accounts/ });
    expect(entry.getAttribute("aria-current")).toBe("page");
    expect(entry.getAttribute("data-testid")).toBe("ai-accounts-nav-item");
    expect(entry.textContent).toContain("Claude · 2 accounts · 1 at limit");
    expect(screen.getByRole("heading", { name: "AI accounts" })).toBeDefined();
    expect(screen.getByTestId("settings-main").textContent).toContain("alex@acme.dev");
  });
});

describe("SettingsPage AI accounts nav palette", () => {
  it("draws every nav entry and sub-list in the Settings palette, not the neutral one", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    const state = { ...emptyState, synced: true, settings: settings({ host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } } }) };
    const sample = { load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null };
    const machines = [{ id: "w4", name: "foundry-w4", listed: true, status: "online" as const, sample, workspaces: [] }];
    await renderApp(<SettingsPage {...pageProps({ state, machines })} />, "/settings/integrations/vims");
    const sublists = within(nav()).getAllByRole("list");
    expect(sublists).toHaveLength(1);
    const classes = [nav(), ...nav().querySelectorAll("*")].map((element) => element.getAttribute("class") ?? "");
    expect(classes.filter((c) => /neutral-/.test(c))).toEqual([]);
  });
});

describe("SettingsPage's menu look", () => {
  const colours = { Operations: "--set-operations", Intelligence: "--set-intelligence", "Review Gates": "--set-review-gates", Integrations: "--set-integrations", Personal: "--set-personal" };
  const headings = (scope: HTMLElement) => [...scope.querySelectorAll<HTMLElement>("p.uppercase")];
  const groupColour = (element: Element) => element.closest<HTMLElement>("[data-group]")!.style.getPropertyValue("--group");

  it("heads each group with its icon, its name and a line, all in the group's colour, and its entries take the same one", async () => {
    await at("/settings/factory");
    expect(Object.fromEntries(headings(nav()).map((h) => [h.textContent, groupColour(h)]))).toEqual(Object.fromEntries(Object.entries(colours).map(([title, token]) => [title, `var(${token})`])));
    const icons = headings(nav()).map((h) => h.querySelector("svg[aria-hidden]")!.innerHTML);
    expect(new Set(icons).size).toBe(5);
    for (const [name, token] of [["Factory", colours.Operations], ["Council", colours.Intelligence], ["Council Review Gate", colours["Review Gates"]], ["Vims", colours.Integrations], ["This browser", colours.Personal]]) {
      expect(groupColour(within(nav()).getByRole("link", { name: new RegExp(`^${name}(?! Review)`) }))).toBe(`var(${token})`);
    }
  });

  it("marks a machine's row, not the Machines entry, while that machine's page is open", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    const machines: MachineView[] = ["studio", "build-box"].map((name, i) => ({ id: `m${i + 1}`, name, listed: true, status: "online", sample: null, workspaces: [] }));
    await renderApp(<SettingsPage {...pageProps({ state: { ...emptyState, synced: true, settings: settings() }, machines })} />, "/settings/machines/m2");
    const washed = [...nav().querySelectorAll("a")].filter((a) => a.className.split(" ").includes("bg-(--group-wash)"));
    expect(washed.map((a) => a.textContent)).toEqual(["build-box"]);
    expect(washed[0]!.getAttribute("aria-current")).toBe("page");
  });

  it("ends each entry in All settings with a › a screen reader does not say, and the menu's entries with none", async () => {
    await at("/settings/factory");
    expect(nav().textContent).not.toContain("›");
    fireEvent.click(screen.getByRole("button", { name: "All settings" }));
    const sheet = await screen.findByRole("dialog", { name: "All settings" });
    const links = within(sheet).getAllByRole("link");
    expect(links.map((l) => l.lastElementChild!.textContent)).toEqual(links.map(() => "›"));
    expect(links.every((l) => l.lastElementChild!.getAttribute("aria-hidden") === "true")).toBe(true);
  });
});

describe("SettingsPage schedules", () => {
  it("lists Schedules directly after Projects, counted from the settings, and shows its page at /settings/schedules", async () => {
    const schedule = { project: "p1", base: "", model: "opus", prompt: "Bump the deps", when: { every: "day" as const, hour: 9, minute: 0 }, zone: "UTC", armed: 0, fired: null };
    const schedules = { s1: { ...schedule, id: "s1", name: "a", paused: false }, s2: { ...schedule, id: "s2", name: "b", paused: true } };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url === "/api/schedules" ? json(200, { schedules: [{ ...schedules.s1, next: null }] }) : json(200, overview))),
    );
    const state = { ...emptyState, synced: true, settings: settings({ schedules }) };
    await renderApp(<SettingsPage {...pageProps({ state })} />, "/settings/schedules");

    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/schedules")).toBe(links.indexOf("/settings/projects") + 1);
    const entry = within(nav()).getByRole("link", { name: /^Schedules/ });
    expect(entry.getAttribute("aria-current")).toBe("page");
    expect(entry.textContent).toContain("2 schedules · 1 paused");
    expect(screen.getByRole("heading", { name: "Schedules" })).toBeDefined();
    expect(await screen.findByRole("listitem", { name: "Bump the deps" })).toBeDefined();
  });
});

describe("SettingsPage skills", () => {
  it("lists Skills directly after AI accounts, counted from the machines' hubs, and shows its page at /settings/skills", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    const hub = (...names: string[]) => names.map((name) => ({ name, description: "d" }));
    const machineHeld = (names: string[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, hub: hub(...names) });
    const state = { ...emptyState, synced: true, settings: settings(), held: { m1: machineHeld(["a", "b"]), m2: machineHeld(["b"]) } };
    await renderApp(<SettingsPage {...pageProps({ state })} />, "/settings/skills");
    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/skills")).toBe(links.indexOf("/settings/accounts") + 1);
    const entry = within(nav()).getByRole("link", { name: /^Skills/ });
    expect(entry.getAttribute("aria-current")).toBe("page");
    expect(entry.textContent).toContain("2 skills");
    expect(screen.getByRole("heading", { name: "Skills" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Add skills" })).toBeNull();
  });

  it("adds every held lesson, exported ones too, to the Skills summary", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview), json(200, overview));
    const lesson = (id: string, exported: boolean) => ({ id, skill: "a", text: "- t", session: "s", project: null, at: 1, exported });
    const held = { m1: { logins: [], skill: false, default: null, gateway: null, vims: null, hub: [{ name: "a", description: "d" }] } };
    const state = { ...emptyState, synced: true, held, settings: settings({ lessons: { l1: lesson("l1", false), l2: lesson("l2", false), l3: lesson("l3", true) } }) };
    await renderApp(<SettingsPage {...pageProps({ state })} />, "/settings/factory");
    expect(within(nav()).getByRole("link", { name: /^Skills/ }).textContent).toContain("1 skill · 3 new lessons");
  });

  it("reads None for Skills when no machine has a hub", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview), json(200, overview));
    const state = { ...emptyState, synced: true, settings: settings(), held: { m1: { logins: [], skill: false, default: null, gateway: null, vims: null } } };
    await renderApp(<SettingsPage {...pageProps({ state })} />, "/settings/factory");
    expect(within(nav()).getByRole("link", { name: /^Skills/ }).textContent).toContain("None");
  });
});

describe("SettingsPage notifications", () => {
  it("lands on the choice a link names", async () => {
    await at("/settings/browser#away");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("switch", { name: "Catch-up when you come back" })));
  });

  it("lands on the Desktop alerts choice itself while the browser blocks its switch", async () => {
    const state = { ...emptyState, synced: true, settings: settings({}) };
    const notify = { notify: { cards: true, desktop: false, away: true }, desktop: "blocked" as const, onChoose: () => {} };
    await renderApp(<SettingsPage {...pageProps({ state, notify })} />, "/settings/browser#desktop");
    const blocked = screen.getByRole("switch", { name: "Desktop alerts" }) as HTMLButtonElement;
    expect(blocked.disabled).toBe(true);
    await waitFor(() => expect((document.activeElement as HTMLElement).dataset.land).toBe("desktop"));
    expect(document.activeElement!.contains(blocked)).toBe(true);
  });

  it.each([
    ["notifications", "Notifications"],
    ["theme", "Theme"],
    ["keyboard", "Keyboard"],
  ])("lands on the section #%s names", async (spot, title) => {
    await at(`/settings/browser#${spot}`);
    const section = screen.getByRole("region", { name: title });
    await waitFor(() => expect(section.contains(document.activeElement)).toBe(true));
  });

  it("lands on nothing for a name that is not one of its choices, or on another page", async () => {
    const first = await at("/settings/browser#poll_seconds");
    expect(screen.getByRole("switch", { name: "Cards in the page" })).toBeDefined();
    expect(document.activeElement).toBe(document.body);
    first.unmount();
    await at("/settings/watching#away");
    expect(document.activeElement).toBe(document.body);
  });
});

describe("unattended work", () => {
  const THIRD = "third";
  const machines = [ME, OTHER, THIRD].map((id, rank): MachineView => ({ id, name: `box ${rank + 1}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [], rank, acting: id === ME }));

  async function open(path: string, away?: AwaySettings) {
    const held = { [ME]: { notify_webhook: false } as MachineHeld, [OTHER]: { notify_webhook: true } as MachineHeld };
    const state = { ...emptyState, synced: true, settings: settings({ ...(away && { away }) }), held };
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    return renderApp(<SettingsPage {...pageProps({ state, machines, here: ME })} />, path);
  }
  const line = "digest 07:30 · webhook on 1 of 3 · not on the coordinator";

  it("sums up the digest and the webhook beside the way to When nobody is watching, and not in the menu", async () => {
    await open("/settings/browser", { digest_at: "07:30", zone: "Europe/Warsaw", notify: [] });
    const head = screen.getByRole("region", { name: "This browser" }).querySelector("header")!;
    expect(within(head).getByText(line)).toBeDefined();
    expect(within(head).getByRole("link", { name: "When nobody is watching →" }).getAttribute("href")).toBe("/settings/watching");
    expect(nav().textContent).not.toContain("digest");
  });

  it("shows nothing beside the button until that setting has been saved once", async () => {
    await open("/settings/browser");
    const page = screen.getByRole("region", { name: "This browser" });
    expect(within(page).getByRole("link", { name: "When nobody is watching →" })).toBeDefined();
    expect(page.textContent).not.toMatch(/digest|webhook/);
  });

  it("marks This browser open in the menu at /settings/watching", async () => {
    await open("/settings/watching");
    const marked = nav().querySelectorAll('[aria-current="page"]');
    expect([...marked].map((l) => l.getAttribute("href"))).toEqual(["/settings/browser"]);
  });

  it("says which machines hold the webhook, from what each one reports", async () => {
    await open("/settings/watching");
    const page = within(screen.getByRole("region", { name: "When nobody is watching" }));
    expect(page.getByRole("link", { name: "box 1: no webhook" })).toBeDefined();
    expect(page.getByRole("link", { name: "box 2: holds the webhook" })).toBeDefined();
    expect(page.getByRole("link", { name: "box 3: unknown" })).toBeDefined();
  });
});

describe("SettingsPage's one frame", () => {
  const studio = { load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null };
  const pages: [string, string][] = [
    ["/settings/factory", "Factory"],
    ["/settings/projects", "Projects"],
    ["/settings/schedules", "Schedules"],
    ["/settings/skills", "Skills"],
    ["/settings/machines", "Machines"],
    ["/settings/machines/machine-1", "Machines"],
    ["/settings/credentials", "Credentials"],
    ["/settings/integrations/vims", "Vims"],
    ["/settings/browser", "This browser"],
    ["/settings/watching", "When nobody is watching"],
    ["/settings/labs", "Labs"],
  ];

  async function open(path: string) {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url === "/api/schedules" ? json(200, { schedules: [] }) : url.startsWith("/api/lessons") ? json(200, { lessons: [] }) : json(200, overview))),
    );
    const state = { ...emptyState, synced: true, settings: settings() };
    const machines = [{ id: "machine-1", name: "studio", listed: true, status: "online" as const, sample: studio, workspaces: [] }];
    return renderApp(<SettingsPage {...pageProps({ state, machines, here: "machine-1", onSchedule: () => {} })} />, path);
  }

  const head = (page: HTMLElement) => page.querySelector("header")!;

  it.each(pages)("%s opens with its name as the page heading and one sentence on what the page holds", async (path, title) => {
    await open(path);
    const page = screen.getByRole("region", { name: title });
    expect(within(head(page)).getByRole("heading", { level: 2 }).textContent).toBe(title);
    const described = page.getAttribute("aria-describedby");
    expect(described).not.toBeNull();
    const intro = document.getElementById(described!);
    expect(head(page).contains(intro)).toBe(true);
    expect(intro!.textContent).toMatch(/^\S.*\.$/);
  });

  it.each([
    ["/settings/projects", "Projects", "Add project"],
    ["/settings/schedules", "Schedules", "Add a schedule"],
    ["/settings/machines", "Machines", "Add machine"],
  ])("%s keeps its add button in the page head, beside the heading", async (path, title, action) => {
    await open(path);
    const page = screen.getByRole("region", { name: title });
    expect(within(head(page)).getByRole("button", { name: action })).toBeDefined();
    expect(within(page).getAllByRole("button", { name: action })).toHaveLength(1);
  });

  it.each(pages)("%s draws its heads, section heads and rows in the Settings palette, not the neutral one", async (path, title) => {
    await open(path);
    const page = screen.getByRole("region", { name: title });
    const heads = [head(page), ...page.querySelectorAll("section > header"), ...page.querySelectorAll("[data-row] > div:first-child")];
    const classes = heads.flatMap((element) => [element, ...element.querySelectorAll("*")]).map((element) => element.getAttribute("class") ?? "");
    expect(classes.filter((c) => /neutral-/.test(c))).toEqual([]);
  });
});

describe("SettingsPage theme choice", () => {
  it.each([
    ["system", "system"],
    ["dark", "dark"],
    ["light", "light"],
  ])("names the choice in the This browser link when %s is stored", async (kept, summary) => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(prefers-color-scheme: light)", media: query }));
    localStorage.setItem("foundry.theme", kept);
    await at("/settings/browser");
    expect(within(nav()).getByRole("link", { name: /^This browser/ }).textContent).toMatch(new RegExp(`^This browser\\s*notifications · ${summary} · keys$`));
  });
});
