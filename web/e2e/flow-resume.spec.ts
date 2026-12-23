import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Locator, type Page, type WebSocketRoute } from "@playwright/test";
import { MAX_FILE_BYTES } from "../src/generated/limits";

interface HeldUp {
  run: string;
  title: string;
  reason?: string;
  resume?: { state: string; version: number };
}

interface Run {
  run: string;
  title: string;
  step: string;
  [key: string]: unknown;
}

interface Status {
  held_up: HeldUp[];
  runs: Run[];
}

interface FleetRecord {
  kind: string;
  owner: string;
  version: number;
  deleted?: boolean;
  body: { id: string; [key: string]: unknown };
}

interface Board {
  now: number;
  snapshot: { protocol: number; records: FleetRecord[] };
  factory: Status[];
  api: Record<string, unknown>;
}

const RUN = "example__tally-sheets__2405__1";
const NEXT_RUN = "example__tally-sheets__2405__2";
const CAPACITY = "no run slot is free, so the resume was not asked; try again once one is";
const CHANGED = "the text of issue 2405 changed since it was approved";
const GONE = "Resume failed (gone): The conversation is gone. Set `factory:ready` to start a fresh run.";

function stuckBoard() {
  const board = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;
  const held = board.factory[0].held_up.find((one) => one.run === RUN);
  if (!held) throw new Error(`${RUN} is not held up in the fixture`);
  const [sid] = (held as HeldUp & { sessions: string[] }).sessions;
  const session = board.snapshot.records.find((record) => record.body.id === sid);
  if (!session) throw new Error(`${RUN} has no build session in the fixture`);
  Object.assign(held, { approved_at: "2026-11-11T00:00:00Z" });
  Object.assign(session.body, { conversation: "c1", run: RUN, since: board.now - 3_600_000 });
  return { board, held, session };
}

interface Answer {
  status: number;
  json: unknown;
}

async function serve(page: Page, board: Board) {
  const app = new URL(process.env.FOUNDRY_E2E_URL ?? "");
  const posts: { path: string; body: unknown }[] = [];
  const served: { answer: Answer; socket?: WebSocketRoute } = { answer: { status: 200, json: { asked: true } } };
  await page.route(
    () => true,
    async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      return route.abort("blockedbyclient");
    },
  );
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = `${request.method()} ${url.pathname}`;
    if (request.method() === "POST" && url.pathname.startsWith("/api/factory/runs/")) {
      posts.push({ path: url.pathname, body: request.postDataJSON() });
      return route.fulfill(served.answer);
    }
    if (key in board.api) return route.fulfill({ status: 200, json: board.api[key] });
    return route.abort("blockedbyclient");
  });
  const { protocol } = board.snapshot;
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        served.socket = ws;
        ws.send(JSON.stringify(board.snapshot));
        for (const status of board.factory) ws.send(JSON.stringify({ type: "factory_status", protocol, status }));
        return;
      }
      void ws.close({ code: 1000, reason: "exited" });
    },
  );
  await page.clock.setFixedTime(board.now);
  return {
    posts,
    answer: (answer: Answer) => {
      served.answer = answer;
    },
    status: (status: Status) => served.socket?.send(JSON.stringify({ type: "factory_status", protocol, status })),
    record: (record: FleetRecord) => served.socket?.send(JSON.stringify({ type: "record", protocol, record })),
  };
}

function asking(board: Board, resume: HeldUp["resume"], reason?: string): Status {
  const status = structuredClone(board.factory[0]);
  for (const held of status.held_up) if (held.run === RUN) Object.assign(held, { resume }, reason && { reason });
  return status;
}

const picture = (what: Locator | Page, name: string) => what.screenshot({ path: test.info().outputPath(`${name}.png`) });

const LOOKS = [
  { name: "wide", viewport: { width: 1440, height: 1420 }, colorScheme: "dark" },
  { name: "phone", viewport: { width: 390, height: 844 }, colorScheme: "dark" },
  { name: "light", viewport: { width: 1440, height: 1420 }, colorScheme: "light" },
] as const;

for (const { name, viewport, colorScheme } of LOOKS) {
  test.describe(name, () => {
    test.use({ viewport, colorScheme });

    test("a stuck run's card shows Resume beside Retry through a refusal, the ask, its start and its failure", async ({ page }) => {
      const { board, held } = stuckBoard();
      const fleet = await serve(page, board);
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
      const card = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: held.title, exact: true });
      const resume = card.getByTestId("resume-run");
      const retry = card.getByRole("button", { name: "Retry", exact: true });

      await expect(resume).toBeEnabled();
      await expect(retry).toBeEnabled();
      const [left, right] = [await retry.boundingBox(), await resume.boundingBox()];
      expect(right?.y).toBe(left?.y);
      expect(right?.x).toBeGreaterThan(left?.x ?? Infinity);
      await picture(card, "1-offer");

      await resume.click();
      const box = card.getByLabel("Message for the resumed session");
      await expect(box).toBeFocused();
      await page.keyboard.type("The rebase is done, go on");
      await picture(card, "2-message");

      fleet.answer({ status: 503, json: { error: CAPACITY } });
      await card.getByRole("button", { name: "Resume now" }).click();
      await expect(card.getByRole("alert")).toContainText(CAPACITY);
      await expect(box).toHaveValue("The rebase is done, go on");
      await picture(card, "3-no-slot");

      fleet.answer({ status: 200, json: { asked: true } });
      await card.getByRole("button", { name: "Resume now" }).click();
      await expect(card).toContainText("Resume asked. The factory takes it up on its next pass.");
      await expect(card.getByRole("alert")).toHaveCount(0);
      await picture(card, "4-asked");
      const sent = { path: `/api/factory/runs/${RUN}/resume`, body: { message: "The rebase is done, go on" } };
      expect(fleet.posts).toEqual([sent, sent]);

      fleet.status(asking(board, { state: "starting", version: 5 }));
      await expect(card).toContainText("Resume is starting.");
      await expect(resume).toBeDisabled();
      await expect(resume).toHaveText("Resuming…");
      await expect(retry).toBeEnabled();
      await picture(card, "5-starting");

      fleet.status(asking(board, { state: "failed", version: 6 }, GONE));
      await expect(card).toContainText("Resume failed (gone)");
      await expect(card.getByRole("alert")).toHaveCount(0);
      await expect(resume).toBeEnabled();
      await expect(retry).toBeEnabled();
      await picture(card, "6-failed");

      await card.getByText(held.title).click();
      const peek = page.getByRole("complementary").filter({ has: page.getByTestId("resume-run") });
      await peek.getByTestId("resume-run").click();
      await expect(peek.getByLabel("Message for the resumed session")).toBeVisible();
      await picture(page, "7-peek");
    });
  });
}

test("a resumed run's card moves from Need you to Building with its new session", async ({ page }) => {
  const { board, held, session } = stuckBoard();
  const fleet = await serve(page, board);
  await page.setViewportSize({ width: 1440, height: 1420 });
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  const stuck = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: held.title, exact: true });
  await expect(stuck).toBeVisible();

  const status = structuredClone(board.factory[0]);
  status.held_up = status.held_up.filter((one) => one.run !== RUN);
  const live = status.runs.find((run) => run.step === "building");
  if (!live) throw new Error("no run is building in the fixture");
  status.runs.push({ ...structuredClone(live), run: NEXT_RUN, title: held.title, workspaces: [session.body.workspace], sessions: ["s-new"], pr_url: null, gating: undefined });
  const version = Math.max(...board.snapshot.records.map((record) => record.version)) + 1;
  fleet.record({ ...session, version, body: { ...session.body, id: "s-new", terminal: "t-new", state: "working", run: NEXT_RUN, resumed_from: session.body.id, since: board.now - 60_000 } });
  fleet.status(status);
  const attention = board.api["GET /api/attention"] as { items: { id: string }[] };
  board.api["GET /api/attention"] = { items: attention.items.filter((item) => item.id !== `run_stuck:${RUN}`) };

  await expect(page.getByRole("region", { name: /^Building/ }).getByRole("article", { name: held.title, exact: true })).toBeVisible();
  await expect(stuck).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Need you", exact: true })).not.toContainText("#2405");
  await picture(page, "building");
});

test("a stuck build session's page offers Retry and Resume, and shows a refusal", async ({ page }) => {
  const { board, session } = stuckBoard();
  for (const record of board.snapshot.records) if (record.kind === "terminal" && record.body.id === session.body.terminal) record.deleted = true;
  const fleet = await serve(page, board);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/terminals/${String(session.body.terminal)}`);

  await expect(page.getByRole("button", { name: "Retry", exact: true })).toBeEnabled();
  await page.getByTestId("resume-run").click();
  await picture(page, "1-message");
  fleet.answer({ status: 409, json: { error: CHANGED } });
  await page.getByRole("button", { name: "Resume now" }).click();
  await expect(page.getByText(CHANGED)).toBeVisible();
  expect(fleet.posts).toEqual([{ path: `/api/factory/runs/${RUN}/resume`, body: null }]);
  await picture(page, "2-refused");
});

async function contrast(pane: Locator, text: Locator): Promise<number> {
  const back = await pane.evaluate((element) => getComputedStyle(element).backgroundColor);
  return text.evaluate((element, back) => {
    const context = document.createElement("canvas").getContext("2d");
    if (!context) throw new Error("the browser has no 2D canvas");
    const luminance = (colour: string) => {
      context.fillStyle = colour;
      context.fillRect(0, 0, 1, 1);
      const [red, green, blue] = [...context.getImageData(0, 0, 1, 1).data].map((byte) => {
        const part = byte / 255;
        return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    };
    const [darker, lighter] = [luminance(back), luminance(getComputedStyle(element).color)].sort((a, b) => a - b);
    return (lighter + 0.05) / (darker + 0.05);
  }, back);
}

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(`in the ${colorScheme} theme`, () => {
    test.use({ colorScheme });

    test("a stuck build session's page is readable with the resume box open", async ({ page }) => {
      const { board, held, session } = stuckBoard();
      for (const record of board.snapshot.records) if (record.kind === "terminal" && record.body.id === session.body.terminal) record.deleted = true;
      await serve(page, board);
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/terminals/${String(session.body.terminal)}`);
      await expect(page.locator("html")).toHaveAttribute("data-theme", colorScheme);

      const pane = page.getByTestId("terminal-pane");
      await expect(pane.getByRole("button", { name: "Retry", exact: true })).toBeEnabled();
      await pane.getByTestId("resume-run").click();
      await expect(pane.getByLabel("Message for the resumed session")).toBeVisible();
      await picture(page, "stuck");

      const texts = {
        heading: pane.getByRole("heading"),
        reason: pane.getByText(held.reason ?? "", { exact: true }),
        Retry: pane.getByRole("button", { name: "Retry", exact: true }),
        Resume: pane.getByRole("button", { name: "Resume", exact: true }),
        "Resume now": pane.getByRole("button", { name: "Resume now", exact: true }),
        Cancel: pane.getByRole("button", { name: "Cancel", exact: true }),
      };
      for (const [name, text] of Object.entries(texts)) expect.soft(await contrast(pane, text), `${name}'s contrast with the page`).toBeGreaterThanOrEqual(4.5);
    });

    test("the amber lines under a terminal are readable", async ({ page }) => {
      const { board, session } = stuckBoard();
      board.api["GET /api/machine"] = { ...(board.api["GET /api/machine"] as object), id: session.owner };
      await serve(page, board);
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/terminals/${String(session.body.terminal)}`);
      await expect(page.locator("html")).toHaveAttribute("data-theme", colorScheme);

      const pane = page.getByTestId("terminal-pane");
      const status = pane.getByText("Not attached yet; trying again", { exact: true });
      const trouble = pane.getByText("video.mov is over 25 MB; nothing was sent", { exact: true });
      await expect(status).toBeVisible();
      const files = await page.evaluateHandle((size) => {
        const transfer = new DataTransfer();
        transfer.items.add(new File([new Uint8Array(size)], "video.mov"));
        return transfer;
      }, MAX_FILE_BYTES + 1);
      await pane.dispatchEvent("drop", { dataTransfer: files });
      await expect(trouble).toBeVisible();
      await picture(page, "amber");

      for (const [name, text] of Object.entries({ status, trouble })) expect.soft(await contrast(text.locator(".."), text), `the ${name} line's contrast with its strip`).toBeGreaterThanOrEqual(4.5);
    });
  });
}

for (const { offers, approval, line, resumes } of [
  { offers: "both", approval: "2026-11-11T00:00:00Z", line: "Stuck. Resume it, or retry for a fresh run.", resumes: 1 },
  { offers: "neither, as its approval is not recorded", approval: null, line: "Stuck. Set factory:ready to start a fresh run.", resumes: 0 },
]) {
  test(`a stuck run's session says what the run offers on the card, in the peek and in the jump list: ${offers}`, async ({ page }) => {
    const { board, held, session } = stuckBoard();
    Object.assign(held, { approved_at: approval });
    for (const record of board.snapshot.records) if (record.kind === "terminal" && record.body.id === session.body.terminal) record.deleted = true;
    if (approval === null) {
      const attention = board.api["GET /api/attention"] as { items: { id: string; retryable?: boolean }[] };
      for (const item of attention.items) if (item.id === `run_stuck:${RUN}`) item.retryable = false;
    }
    await serve(page, board);
    await page.setViewportSize({ width: 1440, height: 1420 });
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    const card = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: held.title, exact: true });
    await expect(card).toBeVisible();
    await expect(card.getByTestId("resume-run")).toHaveCount(resumes);
    await expect(card.getByRole("button", { name: "Retry", exact: true })).toHaveCount(resumes);
    const row = card.getByRole("listitem").filter({ hasText: line });
    await expect(row).toContainText("1h 00m");
    expect(await row.evaluate((item) => item.scrollWidth - item.clientWidth)).toBe(0);
    await picture(card, "1-card");

    await card.getByText(held.title).click();
    const peek = page.getByRole("complementary").filter({ has: page.getByRole("list", { name: "Terminals" }) });
    await expect(peek.getByRole("list", { name: "Terminals" })).toContainText(line);
    await expect(peek.getByTestId("resume-run")).toHaveCount(resumes);
    await picture(page, "2-peek");

    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    await page.keyboard.press("ControlOrMeta+k");
    const jump = page.getByRole("dialog", { name: "Jump to" });
    await jump.getByRole("combobox").fill("fac/2405-1");
    await expect(jump.getByRole("option").nth(1)).toContainText("ago");
    await page.keyboard.press("ArrowDown");
    await expect(jump.getByRole("option", { selected: true })).toContainText("ago");
    await expect(jump).toContainText(line);
    await picture(page, "3-jump");
  });
}
