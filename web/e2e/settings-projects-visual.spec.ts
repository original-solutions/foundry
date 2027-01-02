import { expect, type Page } from "@playwright/test";
import { drawnProjects, projectId } from "./settings-projects-fixture";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";

const test = settingsTest({ frames: ["projects", "project"], ...drawnProjects });

const FACELESS = ["replymate", "tc-llm-bridge", "mesoprep"];
const CHIPLESS = [...FACELESS, "foundry"];
const UNBUILT = ["Check access Button", ...CHIPLESS.map((name) => `${name} Row/Project Chip`)];
const SCHEMA = "mypick Row/building the schema · 25 iss";

const row = (page: Page, name: string) => page.getByRole("button", { name: `Edit ${name}`, exact: true });
const lettered = (page: Page) => CHIPLESS.map((name) => row(page, name).getByTestId("project-chip"));
const schema = (page: Page) => page.locator(`[id="${projectId("mypick")}-about-status"]`);

for (const theme of themes) {
  test(`${theme}: the list of projects matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "projects",
      name: "projects",
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, "/settings/projects");
        await expect(page.getByRole("heading", { name: "8 projects", exact: true })).toBeVisible();
        return pane;
      },
      reference: { remove: UNBUILT, blank: [SCHEMA] },
      hover: () => row(page, "mypick"),
      app: () => ({ remove: lettered(page), blank: [schema(page)] }),
    });
  });

  test(`${theme}: an open project matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "project",
      name: "project",
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, `/settings/projects#project:${projectId("mypick")}`);
        await expect(pane.getByRole("region", { name: "mypick", exact: true })).toBeVisible();
        return pane;
      },
      reference: { remove: [...UNBUILT, "Factory config & Vims  →", "Run settings  →"], blank: [SCHEMA] },
      app: (pane) => ({ remove: [...lettered(page), pane.getByTestId("login-notes"), pane.getByRole("row", { name: /Build workflow/ }), pane.getByTestId("project-sections")], blank: [schema(page)] }),
    });
  });
}
