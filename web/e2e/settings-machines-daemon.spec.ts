import { execFile } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { expect, test, type Page } from "@playwright/test";
import { bin, withoutSessionVars } from "./global-setup";

const SECOND = "second-machine";
const SECOND_ADDRESS = "127.0.0.2";

const daemon = () => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}`;

interface Listed {
  me: string;
  machines: { id: string; name: string }[];
}

const listed = async () => (await (await fetch(`${daemon()}/api/machines`)).json()) as Listed;

async function post(url: string, body: object): Promise<unknown> {
  const answer = await fetch(`${daemon()}${url}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  const text = await answer.text();
  if (!answer.ok) throw new Error(`POST ${url} answered ${answer.status}: ${text}`);
  return text === "" ? undefined : JSON.parse(text);
}

async function fromSecondAddress(): Promise<{ address: string; close: () => void }> {
  const server = net.createServer((near) => {
    const far = net.connect({ host: "127.0.0.1", port: Number(process.env.FOUNDRY_E2E_API_PORT), localAddress: SECOND_ADDRESS });
    near.on("error", () => far.destroy());
    far.on("error", () => near.destroy());
    near.pipe(far).pipe(near);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { address: `127.0.0.1:${(server.address() as net.AddressInfo).port}`, close: () => void server.close() };
}

async function joinSecond(home: string) {
  const tailscale = path.join(home, "tailscale");
  writeFileSync(
    tailscale,
    `#!/bin/sh\ncase "$*" in\nip) echo ${SECOND_ADDRESS} ;;\n"status --self --json") echo '{"Self": {"DNSName": "${SECOND}.e2e.invalid.", "TailscaleIPs": ["${SECOND_ADDRESS}"]}}' ;;\n*) exit 1 ;;\nesac\n`,
  );
  chmodSync(tailscale, 0o755);
  mkdirSync(path.join(home, "data"));
  const { code } = (await post("/api/machines/add", { name: SECOND_ADDRESS })) as { code: string };
  const relay = await fromSecondAddress();
  try {
    await promisify(execFile)(bin("foundryd"), ["join", relay.address, code], {
      env: { ...withoutSessionVars(), FOUNDRY_HOME: path.join(home, "data"), FOUNDRY_SECRETS: "file", FOUNDRY_TAILSCALE: tailscale, HOME: home },
    });
  } finally {
    relay.close();
  }
}

const order = (page: Page) =>
  page
    .getByRole("list", { name: "Coordinator order" })
    .getByRole("listitem")
    .evaluateAll((rows) => rows.map((row) => row.getAttribute("aria-label")));

test.describe("Settings → Machines against a running daemon", () => {
  let home = "";

  test.beforeAll(async () => {
    home = mkdtempSync(path.join(tmpdir(), "fm-"));
    await joinSecond(home);
  });

  test.afterAll(async () => {
    const { me, machines } = await listed();
    for (const { id } of machines) if (id !== me) await post(`/api/machines/${id}/remove`, {});
    await post(`/api/machines/${me}/limits/clear`, {});
    rmSync(home, { recursive: true, force: true });
  });

  test("a new order and an overridden limit hold after a reload, and the rail marks the override", async ({ page }) => {
    const { me, machines } = await listed();
    const own = machines.find((m) => m.id === me)?.name ?? "";

    await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/machines`);
    await expect.poll(async () => (await order(page)).toSorted()).toEqual([own, SECOND].toSorted());
    const [upper, lower] = await order(page);
    const row = page.getByRole("list", { name: "Coordinator order" }).getByRole("listitem", { name: own });
    await expect(row.getByText("1.5", { exact: true })).toBeHidden();

    const answered = page.waitForResponse((answer) => new URL(answer.url()).pathname === "/api/machines/priority");
    await page.getByRole("button", { name: `Reorder ${lower}, 2 of 2.` }).press("ArrowUp");
    expect((await answered).ok()).toBe(true);
    await expect.poll(() => order(page)).toEqual([lower, upper]);

    await row.getByRole("link", { name: own }).first().click();
    await page.getByRole("button", { name: "Override Max load per core" }).click();
    await page.getByRole("spinbutton", { name: "Max load per core" }).fill("1.5");
    await page.getByRole("region", { name: "Unsaved changes" }).getByRole("button", { name: /^Save/ }).click();
    await expect(page.getByRole("region", { name: "Unsaved changes" })).toBeHidden();

    await page.reload();
    await expect(page.getByRole("spinbutton", { name: "Max load per core" })).toHaveValue("1.5");
    await expect(page.getByText(/ · 1 override$/)).toBeVisible();

    await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/machines`);
    await expect.poll(() => order(page)).toEqual([lower, upper]);
    await expect(row.getByText("1.5", { exact: true })).toBeVisible();
    await page.reload();
    await expect.poll(() => order(page)).toEqual([lower, upper]);
    await expect(row.getByText("1.5", { exact: true })).toBeVisible();
  });
});
