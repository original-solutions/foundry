import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Capabilities } from "./api";
import type { MachineView } from "./fleet";
import { MachineKept } from "./MachineKept";
import { SignInWithGithub } from "./SignInWithGithub";
import { ME, OTHER } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

vi.mock("@xterm/xterm", async () => (await import("./test-xterm")).xtermMock(1));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss() {} dispose() {} } }));

const laptop: MachineView = { id: OTHER, name: "laptop", listed: true, status: "online", sample: null, workspaces: [] };
const speaking = (settings: boolean): Record<string, Capabilities> => ({ [OTHER]: { machine_settings: settings, hosts: settings } });
const started = { sign_in: "s1", terminal: "t1" };
const signedIn = { state: "signed_in", login: "Octo-Cat", no_push: [], unchecked: [] };
const OWNER = "If the repo belongs to an organisation, an owner may need to give this account access or approve GitHub CLI.";
const START = `/api/machines/${OTHER}/github/sign-in`;

describe("Sign in with GitHub", () => {
  beforeEach(() => {
    FakeSocket.install();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
  });

  afterEach(endTest);

  function daemon(
    outcome: () => Response | Promise<Response> = () => json(200, signedIn),
    start: () => Response | Promise<Response> = () => json(200, started),
    cancelled: () => Response = () => new Response(null, { status: 200 }),
  ) {
    return fakeDaemon({
      "POST /api/machines/:id/github/sign-in": () => start(),
      "GET /api/machines/:id/github/sign-in/:id": () => outcome(),
      "POST /api/machines/:id/github/sign-in/:id/cancel": () => cancelled(),
    });
  }

  const daemonRestart = (fake: ReturnType<typeof daemon>) => fake.answer("POST /api/machines/:id/github/sign-in", () => json(200, { sign_in: "s2", terminal: "t2" }));
  const pending = () => json(200, { state: "pending" });
  const stuck = () => json(500, { error: "the sign-in's terminal could not be closed; cancel it again" });
  const show = async (capabilities = speaking(true)) => {
    const page = await renderApp(withFleet(<MachineKept machine={laptop} held={{ logins: ["octo"], skill: true, default: "octo", gateway: null, vims: null }} capabilities={capabilities} here={ME} />));
    const add = screen.queryByRole("button", { name: "Add login" });
    if (add) fireEvent.click(add);
    return page;
  };
  const signIn = () => screen.getByRole("button", { name: "Sign in with GitHub" });
  const terminal = () => screen.findByTestId("sign-in-terminal-modal");
  const cancels = (fake: { reads: { url: string; method: string }[] }) => fake.reads.filter((c) => c.method === "POST" && c.url === `${START}/s1/cancel`).length;
  const settle = (ms: number) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

  it("sits above the paste form, which stays", async () => {
    daemon();
    await show();
    const token = screen.getByLabelText("Token");
    expect(signIn().compareDocumentPosition(token) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add token" })).toBeDefined();
  });

  it("closes by itself and names the login on the first-run screen, and a failure stays", async () => {
    let outcome: unknown = { state: "failed", reason: "You cancelled the sign-in." };
    const fake = daemon(() => json(200, outcome));
    const onSignedIn = vi.fn();
    const onOpen = vi.fn();
    await renderApp(withFleet(<SignInWithGithub machine={laptop} editable here={ME} first={{ onSignedIn, onOpen }} />));
    expect(signIn()).toBe(document.activeElement);
    expect(screen.queryByText(/paste it below/)).toBeNull();
    fireEvent.click(signIn());
    expect((await screen.findByTestId("sign-in-failed-modal")).textContent).toContain("You cancelled the sign-in.");
    expect(onSignedIn).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    outcome = signedIn;
    daemonRestart(fake);
    fireEvent.click(signIn());
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledExactlyOnceWith("Octo-Cat"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onOpen.mock.calls.map(([open]) => open)).toEqual([false, true, false, true, false]);
    expect(cancels(fake)).toBe(0);
  });

  it("is not offered while the machine is locked", async () => {
    daemon();
    await show(speaking(false));
    expect(screen.queryByRole("button", { name: "Sign in with GitHub" })).toBeNull();
  });

  it("starts the sign-in on the machine and opens its terminal through that machine", async () => {
    const fake = daemon(pending);
    await show();
    fireEvent.click(signIn());
    const dialog = await terminal();
    expect(within(dialog).getByRole("heading", { name: "Sign in with GitHub" })).toBeDefined();
    expect(dialog.textContent).toContain("Signing in on laptop. Finish the sign-in in your browser.");
    expect(fake.reads.filter((c) => c.method === "POST").map((c) => c.url)).toEqual([START]);
    await waitFor(() => expect(FakeSocket.all.length).toBeGreaterThan(0));
    const url = new URL(FakeSocket.last().url);
    expect(url.pathname).toBe("/api/terminals/t1");
    expect(url.searchParams.get("machine")).toBe(OTHER);
  });

  it("opens above the page's cover, so its link and its close button can be pressed", async () => {
    daemon(pending);
    await show();
    fireEvent.click(signIn());
    const dialog = await terminal();
    const cover = document.querySelector('[class*="--set-scrim"]')!;
    expect(cover.compareDocumentPosition(dialog) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("starts one sign-in when pressed twice", async () => {
    let answer: (r: Response) => void = () => {};
    const fake = daemon(pending, () => new Promise<Response>((resolve) => (answer = resolve)));
    await show();
    fireEvent.click(signIn());
    await waitFor(() => expect(signIn().hasAttribute("disabled")).toBe(true));
    fireEvent.click(signIn());
    await act(async () => answer(json(200, started)));
    await terminal();
    expect(fake.reads.filter((c) => c.method === "POST" && c.url === START)).toHaveLength(1);
  });

  it.each([
    [503, "GitHub CLI (gh) is not installed on this machine. Install it from https://cli.github.com, then start the sign-in again."],
    [503, "laptop runs an older Foundry, which cannot sign in with GitHub: update laptop"],
    [500, "the sign-in could not start; see the daemon log"],
  ])("shows a refused start and opens no dialog: %s %s", async (status, error) => {
    daemon(undefined, () => json(status, { error }));
    await show();
    fireEvent.click(signIn());
    expect((await screen.findByRole("alert")).textContent).toBe(error);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(FakeSocket.all).toEqual([]);
    expect(signIn().hasAttribute("disabled")).toBe(false);
  });

  it("says which account signed in, with no list when every repo can be pushed to", async () => {
    const fake = daemon();
    await show();
    fireEvent.click(signIn());
    const result = await screen.findByTestId("signed-in-modal");
    expect(result.textContent).toContain("Signed in as Octo-Cat on laptop.");
    expect(result.textContent).not.toContain(OWNER);
    expect(within(result).queryByRole("list")).toBeNull();
    fireEvent.click(within(result).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId("signed-in-modal")).toBeNull());
    expect(cancels(fake)).toBe(0);
  });

  it("lists the projects whose repo the account cannot push to, and those not checked, with who to ask", async () => {
    daemon(() =>
      json(200, {
        ...signedIn,
        no_push: [{ project: "Shop", repo: "acme/shop" }, { project: "Blog", repo: "acme/blog" }],
        unchecked: [{ project: "Vault", repo: "acme/vault" }],
      }),
    );
    await show();
    fireEvent.click(signIn());
    const result = await screen.findByTestId("signed-in-modal");
    const items = (name: string) => within(within(result).getByRole("list", { name })).getAllByRole("listitem").map((li) => li.textContent);
    expect(items("Octo-Cat cannot push to")).toEqual(["Shop (acme/shop)", "Blog (acme/blog)"]);
    expect(items("Could not be checked")).toEqual(["Vault (acme/vault)"]);
    expect(within(result).getByText(OWNER)).toBeDefined();
  });

  it.each(["no_push", "unchecked"])("adds who to ask when only %s lists a repo", async (only) => {
    daemon(() => json(200, { ...signedIn, [only]: [{ project: "Shop", repo: "acme/shop" }] }));
    await show();
    fireEvent.click(signIn());
    const result = await screen.findByTestId("signed-in-modal");
    expect(within(result).getAllByRole("list")).toHaveLength(1);
    expect(within(result).getByText(OWNER)).toBeDefined();
  });

  it("asks again when the terminal ends, and shows a failed sign-in's reason", async () => {
    let answer = pending;
    daemon(() => answer());
    await show();
    fireEvent.click(signIn());
    const dialog = await terminal();
    await waitFor(() => expect(FakeSocket.all.length).toBeGreaterThan(0));
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    expect(dialog.textContent).toContain("Checking the sign-in on laptop.");
    answer = () => json(200, { state: "failed", reason: "GitHub gave this sign-in a token that expires." });
    const failed = await screen.findByTestId("sign-in-failed-modal", {}, { timeout: 3000 });
    expect(failed.textContent).toContain("GitHub gave this sign-in a token that expires.");
  });

  it("cancels the sign-in when its dialog is closed before it ends", async () => {
    const fake = daemon(pending);
    await show();
    fireEvent.click(signIn());
    fireEvent.click(within(await terminal()).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(cancels(fake)).toBe(1));
    expect(screen.queryByRole("dialog")).toBeNull();
    await settle(50);
    expect(cancels(fake)).toBe(1);
  });

  it("cancels the sign-in when the page goes away before it ends", async () => {
    const fake = daemon(pending);
    const { unmount } = await show();
    fireEvent.click(signIn());
    await terminal();
    expect(cancels(fake)).toBe(0);
    unmount();
    await waitFor(() => expect(cancels(fake)).toBe(1));
  });

  it("cancels a sign-in that starts after the page went away", async () => {
    let answer: (r: Response) => void = () => {};
    const fake = daemon(pending, () => new Promise<Response>((resolve) => (answer = resolve)));
    const { unmount } = await show();
    fireEvent.click(signIn());
    await waitFor(() => expect(signIn().hasAttribute("disabled")).toBe(true));
    unmount();
    await settle(20);
    expect(cancels(fake)).toBe(0);
    await act(async () => answer(json(200, started)));
    await waitFor(() => expect(cancels(fake)).toBe(1));
  });

  describe("a cancel that is refused", () => {
    async function closed(cancelled: () => Response) {
      const fake = daemon(pending, undefined, cancelled);
      await show();
      fireEvent.click(signIn());
      const dialog = await terminal();
      vi.useFakeTimers();
      fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      return fake;
    }

    it("is sent again until the terminal closes", async () => {
      const answers = [stuck()];
      const fake = await closed(() => answers.shift() ?? new Response(null, { status: 200 }));
      expect(cancels(fake)).toBe(2);
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("is sent again after the page went away", async () => {
      const answers = [stuck()];
      const fake = daemon(pending, undefined, () => answers.shift() ?? new Response(null, { status: 200 }));
      const { unmount } = await show();
      fireEvent.click(signIn());
      await terminal();
      vi.useFakeTimers();
      unmount();
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      expect(cancels(fake)).toBe(2);
    });

    it("is given up after three tries, and says why", async () => {
      expect(cancels(await closed(stuck))).toBe(3);
      expect(screen.getByRole("alert").textContent).toBe("the sign-in's terminal could not be closed; cancel it again");
    });

    it("is no longer shown once another sign-in starts", async () => {
      await closed(stuck);
      vi.useRealTimers();
      fireEvent.click(signIn());
      await terminal();
      expect(screen.queryByRole("alert", { hidden: true })).toBeNull();
    });

    it.each([
      [404, "no such sign-in"],
      [409, "it is too late to cancel this sign-in: its account signed in, and this machine is storing its token or has stored it"],
    ])("is not sent again when there is nothing left to cancel: %s", async (status, error) => {
      expect(cancels(await closed(() => json(status, { error })))).toBe(1);
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });

  it("scrolls a long list of repos between a title and a Done button that stay in view", async () => {
    const no_push = Array.from({ length: 60 }, (_, at) => ({ project: `Project ${at}`, repo: `acme/repo-${at}` }));
    daemon(() => json(200, { ...signedIn, no_push }));
    await show();
    fireEvent.click(signIn());
    const dialog = await screen.findByTestId("signed-in-modal");
    expect(dialog.className).toContain("md:max-h-[calc(100dvh-32px)]");
    const body = within(dialog).getByRole("list").closest(".overflow-y-auto");
    expect(body?.className).toMatch(/\bmin-h-0\b/);
    expect(body?.className).not.toMatch(/\bshrink-0\b/);
    expect(body?.contains(within(dialog).getByRole("heading"))).toBe(false);
    expect(body?.contains(within(dialog).getByRole("button", { name: "Done" }))).toBe(false);
  });

  it("keeps the dialog open while the link to the machine is down", async () => {
    const fake = daemon(pending);
    let locked: (c: Record<string, Capabilities>) => void = () => {};
    function Harness() {
      const [capabilities, set] = useState(speaking(true));
      locked = set;
      return <MachineKept machine={laptop} capabilities={capabilities} here={ME} />;
    }
    await renderApp(withFleet(<Harness />));
    fireEvent.click(screen.getByRole("button", { name: "Add login" }));
    fireEvent.click(signIn());
    const dialog = await terminal();
    act(() => locked({}));
    expect(screen.getByTestId("sign-in-terminal-modal")).toBe(dialog);
    expect(cancels(fake)).toBe(0);
  });

  describe("a sign-in still open when its test ends", () => {
    it.each([
      ["a cancel that is answered", () => new Response(null, { status: 200 }), 1],
      ["a cancel that is refused", stuck, 3],
    ])("sends nothing to the next test's daemon: %s", async (_, cancelled, tries) => {
      const ended = daemon(pending, undefined, cancelled);
      await show();
      fireEvent.click(signIn());
      await terminal();
      await endTest();
      vi.useFakeTimers();
      cleanup();
      await vi.advanceTimersByTimeAsync(500);
      const next = daemon();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(cancels(next)).toBe(0);
      expect(cancels(ended)).toBe(tries);
    });
  });
});
